// Phase 6 M6.3 `3.5` / `3.6` (S6.6): the real Web UI against a real daemon, Chromium and Firefox.
import { execFileSync } from "node:child_process";
import { createHash, randomBytes } from "node:crypto";
import { readFileSync } from "node:fs";
import { basename } from "node:path";
import { expect, request as pwRequest, test } from "@playwright/test";

// Where the page is, with its final slash: `https://localhost:<port>/` or `.../downdeck/`. `ORIGIN` is
// what a browser sends as `Origin` from there.
const PAGE = process.env.E2E_URL;
const MODE = process.env.E2E_MODE;
const ORIGIN = PAGE && new URL(PAGE).origin;
const KEY = process.env.E2E_KEY;
const READ_KEY = process.env.E2E_READ_KEY;
const SESSION_COOKIE = process.env.E2E_COOKIE;
const LOCKED_CSP =
  "default-src 'none'; script-src 'self'; style-src 'self'; style-src-attr 'unsafe-inline'; img-src 'self'; font-src 'self'; connect-src 'self'; manifest-src 'self'; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'";

test.beforeAll(() => {
  expect(PAGE, "E2E_URL").toBeTruthy();
  expect(KEY, "E2E_KEY").toBeTruthy();
});

async function signIn(page, key = KEY) {
  await page.goto("./");
  await page.getByLabel("API key").fill(key);
  await page.getByRole("button", { name: "Sign in" }).click();
}

/** Collects what the Content-Security-Policy refused, and errors of the page. */
function watchCsp(page) {
  const violations = [];
  page.on("console", (m) => {
    if (/content security policy|violates the following/i.test(m.text())) violations.push(m.text());
  });
  page.on("pageerror", (e) => violations.push(String(e)));
  return violations;
}

const rowOf = (page, name) => page.getByRole("row", { name: new RegExp(name.replaceAll(".", "\\.")) });

/** Adds a paused download, which needs no network, and returns its row. */
async function addPaused(page, name) {
  await page.getByRole("button", { name: "Add", exact: true }).click();
  await page.getByLabel("Links").fill(`https://example.com/${name}`);
  await page.getByLabel("Start paused").check();
  await page.getByRole("dialog", { name: "Add download" }).getByRole("button", { name: "Add download" }).click();
  const row = rowOf(page, name);
  await expect(row).toBeVisible();
  await expect(row).toContainText("Paused");
  return row;
}

/** Answers the question that "Remove" asks, and returns the status of the request. */
async function confirmRemove(page) {
  await page.getByRole("button", { name: "Remove", exact: true }).click();
  const removed = page.waitForResponse((r) => r.request().method() === "DELETE" && r.url().includes("/v1/downloads/"));
  await page.getByRole("alertdialog", { name: "Remove this download?" }).getByRole("button", { name: "Remove from list" }).click();
  return (await removed).status();
}

/** A browser-less API client that logs in like the UI does and keeps its cookie + CSRF value. */
async function apiSession(key = KEY) {
  const ctx = await pwRequest.newContext({ baseURL: PAGE, ignoreHTTPSErrors: true });
  const res = await ctx.post("v1/auth/session", {
    headers: { Origin: ORIGIN, "Content-Type": "application/json" },
    data: { key },
  });
  expect(res.status(), await res.text()).toBe(200);
  const { csrf, scope } = await res.json();
  return { ctx, csrf, scope };
}

// -------------------------------------------------------------------------------------------
// Login, cookie, zero client-side storage, CSP (S6.6)
// -------------------------------------------------------------------------------------------

test("the shell carries the locked CSP and headers, and runs without a single CSP violation", async ({ page, browserName }) => {
  const violations = watchCsp(page);
  const res = await page.goto("./");
  expect(res.status()).toBe(200);
  const h = res.headers();
  expect(h["content-security-policy"]).toBe(LOCKED_CSP);
  expect(h["x-content-type-options"]).toBe("nosniff");
  expect(h["referrer-policy"]).toBe("no-referrer");
  expect(h["cross-origin-opener-policy"]).toBe("same-origin");
  expect(h["cache-control"]).toBe("no-store");
  await expect(page.getByLabel("API key")).toBeVisible();
  await signIn(page);
  await expect(page.getByRole("toolbar", { name: "Main toolbar" })).toBeVisible();
  expect(violations, violations.join("\n")).toEqual([]);
  console.log(`S7.8 ${MODE} ${browserName}: CSP enforced, 0 violations`);
});

test("login sets a hardened host-only cookie and leaves no secret in any browser storage", async ({ page, context, browserName }) => {
  await signIn(page);
  await expect(page.getByRole("toolbar", { name: "Main toolbar" })).toBeVisible();
  const cookies = (await context.cookies()).filter((c) => c.name === SESSION_COOKIE);
  expect(cookies.length).toBe(1);
  const [c] = cookies;
  expect(c.httpOnly).toBe(true);
  expect(c.secure).toBe(true);
  expect(c.sameSite).toBe("Strict");
  expect(c.path).toBe("/");
  expect(c.domain.startsWith("."), `host-only cookie (no Domain attribute), got ${c.domain}`).toBe(false);
  const storage = await page.evaluate(() => ({
    local: window.localStorage.length,
    session: window.sessionStorage.length,
    cookie: document.cookie,
  }));
  expect(storage).toEqual({ local: 0, session: 0, cookie: "" });
  // The API key never lingers in the DOM.
  expect(await page.content()).not.toContain(KEY);
  console.log(`S7.8 ${MODE} ${browserName}: cookie ${SESSION_COOKIE} httpOnly=${c.httpOnly} secure=${c.secure} sameSite=${c.sameSite} path=${c.path} domain=${c.domain}; localStorage=0 sessionStorage=0 document.cookie=""`);
});

test("a wrong key shows guidance and sets no session cookie", async ({ page, context }) => {
  await signIn(page, "ddk_aaaaaaaa_" + "b".repeat(43));
  await expect(page.getByRole("alert")).toContainText("not accepted");
  expect((await context.cookies()).filter((c) => c.name === SESSION_COOKIE)).toEqual([]);
});

// -------------------------------------------------------------------------------------------
// Workspace: list, add, resume/cancel through CSRF-protected requests, live WSS, peers, logout
// -------------------------------------------------------------------------------------------

test("add, resume and cancel work through CSRF-protected POSTs and the list updates live over WSS", async ({ page, browserName }) => {
  const sockets = [];
  page.on("websocket", (ws) => sockets.push(ws));
  const mutations = [];
  page.on("request", (r) => {
    if (r.method() !== "GET") mutations.push({ method: r.method(), url: r.url(), csrf: r.headers()["x-downdeck-csrf"] });
  });
  await signIn(page);
  await expect(page.getByRole("toolbar", { name: "Main toolbar" })).toBeVisible();

  // Live WSS on the same origin, authenticated by the cookie.
  await expect.poll(() => sockets.length, { timeout: 15_000 }).toBeGreaterThan(0);
  expect(sockets[0].url()).toBe(`${PAGE.replace("https:", "wss:")}v1/events?interval_ms=250`);
  await expect(page.getByRole("status", { name: /Live updates: live/ })).toBeVisible();

  // Add (paused, so the test needs no network).
  const row = await addPaused(page, `e2e-${browserName}-${Date.now()}.bin`);

  // Resume: a CSRF-protected POST answered 204, and the row leaves "Paused" without a reload.
  await row.click();
  const resumed = page.waitForResponse((r) => r.url().includes("/resume") && r.request().method() === "POST");
  await page.getByRole("button", { name: "Resume", exact: true }).click();
  expect((await resumed).status()).toBe(204);
  await expect(row).not.toContainText("Paused", { timeout: 20_000 });

  // Remove: another CSRF-protected request (always offered, whatever state the transfer reached).
  expect(await confirmRemove(page)).toBe(204);
  await expect(row).toHaveCount(0);

  // Cancel on a paused download (a stable state: the button does not vanish under the click).
  const row2 = await addPaused(page, `e2e-cancel-${browserName}-${Date.now()}.bin`);
  await row2.click();
  const cancelled = page.waitForResponse((r) => r.url().includes("/cancel") && r.request().method() === "POST");
  await page.getByRole("button", { name: "Cancel", exact: true }).click();
  expect((await cancelled).status()).toBe(204);
  await expect(row2).toContainText("Cancelled");
  expect(await confirmRemove(page)).toBe(204);

  // Every state-changing request the UI made (login excepted) carried the CSRF header.
  const state = mutations.filter((m) => !m.url.endsWith("/v1/auth/session"));
  expect(state.length).toBeGreaterThanOrEqual(6);
  for (const m of state) expect(m.csrf, `${m.method} ${m.url}`).toBeTruthy();
  console.log(`S7.8 ${MODE} ${browserName}: ${state.length} state-changing requests all carried X-Downdeck-CSRF; WSS ${sockets[0].url()}`);
});

test("Remove asks first: the question sends nothing, keeps the focus inside, and names the file", async ({ page, browserName }) => {
  const violations = watchCsp(page);
  const deletes = [];
  page.on("request", (r) => r.method() === "DELETE" && r.url().includes("/v1/downloads/") && deletes.push(r.url()));
  await signIn(page);
  const name = `e2e-remove-${browserName}-${Date.now()}.bin`;
  const row = await addPaused(page, name);
  await row.click();
  const remove = page.getByRole("button", { name: "Remove", exact: true });
  await remove.click();
  const question = page.getByRole("alertdialog", { name: "Remove this download?" });
  await expect(question).toContainText(name);
  await expect(question).toContainText("Files on the server's disk are not deleted.");
  await expect(question.getByRole("button", { name: "Keep" })).toBeFocused();
  for (let i = 0; i < 4; i++) {
    await page.keyboard.press("Tab");
    expect(await question.evaluate((el) => el.contains(document.activeElement))).toBe(true);
  }
  await page.keyboard.press("Escape");
  await expect(question).toHaveCount(0);
  await expect(remove).toBeFocused();
  expect(deletes).toEqual([]);
  await expect(row).toBeVisible();

  expect(await confirmRemove(page)).toBe(204);
  await expect(row).toHaveCount(0);
  await expect(page.getByRole("grid", { name: "Downloads" })).toBeFocused();
  expect(deletes).toHaveLength(1);
  expect(violations).toEqual([]);
});

test("a running download is explained with measured numbers", async ({ page }) => {
  const violations = watchCsp(page);
  await signIn(page);
  await rowOf(page, process.env.E2E_SLOW).click();
  const why = page.getByRole("region", { name: "Why is this slow?" });
  await expect(why).toBeVisible();
  await expect(why).toContainText(/Measured: .*\d of 2 connections/, { timeout: 30_000 });
  await expect(why.getByRole("button")).toHaveCount(0);
  // A finished download has nothing to explain.
  await rowOf(page, basename(process.env.E2E_DONE)).click();
  await expect(why).toHaveCount(0);
  expect(violations).toEqual([]);
});

test("an exported receipt is the daemon's own, and the command line accepts it with the file", async ({ page, browserName }) => {
  const violations = watchCsp(page);
  await signIn(page);
  const file = basename(process.env.E2E_DONE);
  await rowOf(page, file).click();
  await expect(page.getByText("Signed by this installation — detects later changes; does not prove origin to third parties")).toBeVisible();
  const [download] = await Promise.all([page.waitForEvent("download"), page.getByRole("button", { name: "Export receipt" }).click()]);
  expect(download.suggestedFilename()).toBe(`${file}.downdeck-receipt.json`);
  const saved = await download.path();
  expect(JSON.parse(readFileSync(saved, "utf8")).filename).toBe(file);
  const report = JSON.parse(
    execFileSync(process.env.E2E_DOWNDECK, ["--portable", process.env.E2E_PORTABLE, "--json", "receipt", "verify", saved, "--file", process.env.E2E_DONE], { encoding: "utf8" }),
  );
  expect(report).toMatchObject({ receipt: "unchanged", signer: "this_installation", file_matches: true });
  expect(violations).toEqual([]);
  console.log(`M8.3 ${MODE} ${browserName}: ${download.suggestedFilename()} verified: receipt ${report.receipt}, signer ${report.signer}, file matches`);
});

test("on a phone the filters stay usable, targets are large enough and nothing overflows", async ({ page, browserName }) => {
  const violations = watchCsp(page);
  await page.setViewportSize({ width: 390, height: 844 });
  const overflow = () => page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);
  await page.goto("./");
  expect(await overflow()).toBe(0);
  await signIn(page);
  const slow = rowOf(page, process.env.E2E_SLOW);
  const done = rowOf(page, basename(process.env.E2E_DONE));
  await expect(slow).toBeVisible();
  expect(await overflow()).toBe(0);

  const filters = page.getByRole("navigation", { name: "Filters" });
  await expect(filters).toBeInViewport({ ratio: 1 });
  const completed = filters.getByRole("button", { name: /^Completed\s*\d+$/ });
  await completed.click();
  await expect(completed).toBeInViewport({ ratio: 1 });
  await expect(completed).toHaveAttribute("aria-current", "true");
  await expect(done).toBeVisible();
  await expect(slow).toHaveCount(0);
  await filters.getByRole("button", { name: /^All/ }).click();
  await expect(slow).toBeVisible();
  // The strip scrolls to the categories; the page itself does not move.
  const category = filters.getByRole("list", { name: "Types" }).getByRole("button").last();
  await category.scrollIntoViewIfNeeded();
  await category.click();
  await expect(category).toHaveAttribute("aria-pressed", "true");
  await category.click();

  await done.click();
  await expect(page.getByRole("button", { name: "Export receipt" })).toBeInViewport();
  expect(await overflow()).toBe(0);
  const small = await page.evaluate(() =>
    [...document.querySelectorAll("button, input:not([type=checkbox])")]
      .filter((el) => el.checkVisibility())
      .map((el) => ({ name: el.getAttribute("aria-label") ?? el.textContent.trim(), height: el.getBoundingClientRect().height }))
      .filter((el) => el.height < 36),
  );
  expect(small).toEqual([]);
  await page.getByRole("button", { name: "Remove", exact: true }).click();
  await expect(page.getByRole("alertdialog")).toBeInViewport({ ratio: 1 });
  expect(await overflow()).toBe(0);
  await page.keyboard.press("Escape");
  expect(violations).toEqual([]);
  console.log(`M8.3 ${MODE} ${browserName}: 390x844, no horizontal overflow, every target at least 36 px high`);
});

test("a read-only key sees the list but gets no control surface", async ({ page }) => {
  await signIn(page, READ_KEY);
  await expect(page.getByRole("toolbar", { name: "Main toolbar" })).toBeVisible();
  await expect(page.getByText("view only")).toBeVisible();
  await expect(page.getByRole("button", { name: "Add" })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Settings" })).toHaveCount(0);
});

test("logout clears the session cookie and the API refuses the old session", async ({ page, context }) => {
  await signIn(page);
  await expect(page.getByRole("toolbar", { name: "Main toolbar" })).toBeVisible();
  const before = (await context.cookies()).filter((c) => c.name === SESSION_COOKIE);
  expect(before.length).toBe(1);
  await page.getByRole("button", { name: "Sign out" }).click();
  await expect(page.getByLabel("API key")).toBeVisible();
  expect((await context.cookies()).filter((c) => c.name === SESSION_COOKIE)).toEqual([]);
  // Replaying the old session cookie is refused: the server destroyed it.
  const replay = await pwRequest.newContext({ baseURL: PAGE, ignoreHTTPSErrors: true, extraHTTPHeaders: { Cookie: `${SESSION_COOKIE}=${before[0].value}` } });
  expect((await replay.get("v1/health")).status()).toBe(401);
  await replay.dispose();
});

// -------------------------------------------------------------------------------------------
// Hostile requests (T32): CSRF, login CSRF, cross-site WebSocket hijacking
// -------------------------------------------------------------------------------------------

test("a state-changing request without (or with a wrong) X-Downdeck-CSRF is a 403", async () => {
  const { ctx } = await apiSession();
  const noCsrf = await ctx.post("v1/downloads/pause-all", { headers: { Origin: ORIGIN } });
  expect(noCsrf.status()).toBe(403);
  const wrong = await ctx.post("v1/downloads/pause-all", { headers: { Origin: ORIGIN, "X-Downdeck-CSRF": "0".repeat(64) } });
  expect(wrong.status()).toBe(403);
  await ctx.dispose();
});

test("a foreign (or missing) Origin on POST /v1/auth/session is a 403 (login CSRF)", async () => {
  const ctx = await pwRequest.newContext({ baseURL: PAGE, ignoreHTTPSErrors: true });
  for (const origin of ["https://evil.example", "http://localhost", `${ORIGIN}.evil.example`]) {
    const res = await ctx.post("v1/auth/session", { headers: { Origin: origin, "Content-Type": "application/json" }, data: { key: KEY } });
    expect(res.status(), origin).toBe(403);
  }
  const noOrigin = await ctx.post("v1/auth/session", { headers: { "Content-Type": "application/json" }, data: { key: KEY } });
  expect(noOrigin.status()).toBe(403);
  await ctx.dispose();
});

test("a WebSocket upgrade from a foreign Origin is refused even with a valid session cookie", async () => {
  const { ctx } = await apiSession();
  const upgrade = (origin) =>
    ctx.get("v1/events", {
      headers: {
        ...(origin ? { Origin: origin } : {}),
        Connection: "Upgrade",
        Upgrade: "websocket",
        "Sec-WebSocket-Version": "13",
        "Sec-WebSocket-Key": randomBytes(16).toString("base64"),
      },
      failOnStatusCode: false,
      maxRedirects: 0,
      // The daemon closes the connection after a refusal, and the client may just be using it again.
      maxRetries: 3,
    });
  expect((await upgrade("https://evil.example")).status()).toBe(403);
  expect((await upgrade(`${ORIGIN}.evil.example`)).status()).toBe(403);
  await ctx.dispose();
});

// -------------------------------------------------------------------------------------------
// Peers: counts and webseed host only over the network
// -------------------------------------------------------------------------------------------

function bencode(v) {
  if (Buffer.isBuffer(v)) return Buffer.concat([Buffer.from(`${v.length}:`), v]);
  if (typeof v === "string") return bencode(Buffer.from(v));
  if (typeof v === "number") return Buffer.from(`i${v}e`);
  if (Array.isArray(v)) return Buffer.concat([Buffer.from("l"), ...v.map(bencode), Buffer.from("e")]);
  const keys = Object.keys(v).sort();
  return Buffer.concat([Buffer.from("d"), ...keys.flatMap((k) => [bencode(k), bencode(v[k])]), Buffer.from("e")]);
}

function tinyTorrent(name) {
  const body = Buffer.alloc(16384, 7);
  const info = { length: body.length, name, "piece length": 16384, pieces: createHash("sha1").update(body).digest() };
  return bencode({ info, "url-list": [`https://example.com/${name}`] });
}

test("GET /v1/downloads/{id}/peers over HTTPS returns counts and webseed hosts, never peer addresses", async () => {
  const { ctx, csrf } = await apiSession();
  // An HTTP download: not a torrent.
  const http = await ctx.post("v1/downloads", {
    headers: { Origin: ORIGIN, "X-Downdeck-CSRF": csrf },
    data: { url: "https://example.com/peers-http.bin", start_paused: true },
  });
  expect(http.status(), await http.text()).toBe(201);
  const httpId = (await http.json()).id;
  const plain = await (await ctx.get(`v1/downloads/${httpId}/peers`)).json();
  expect(plain).toMatchObject({ is_torrent: false, peer_count: 0, peers: [], webseeds: [] });

  // A torrent (tiny, with a public web seed): remote callers get the redacted view.
  const name = `peers-${Date.now()}.bin`;
  const tor = await ctx.post("v1/protocols/torrent", {
    headers: { Origin: ORIGIN, "X-Downdeck-CSRF": csrf },
    data: { magnet_or_torrent_b64: tinyTorrent(name).toString("base64") },
  });
  expect(tor.status(), await tor.text()).toBeLessThan(300);
  const torId = (await tor.json()).id;
  const res = await ctx.get(`v1/downloads/${torId}/peers`);
  expect(res.status()).toBe(200);
  const body = await res.json();
  expect(body.is_torrent).toBe(true);
  expect(body.peers).toEqual([]);
  expect(body.peers_redacted).toBe(true);
  expect(typeof body.peer_count).toBe("number");
  expect(JSON.stringify(body)).not.toMatch(/\b\d{1,3}\.\d{1,3}\.\d{1,3}\.\d{1,3}:\d+/);
  for (const w of body.webseeds) expect(w.host).toBe("example.com");
  // Unknown id: 404.
  expect((await ctx.get("v1/downloads/00000000-0000-0000-0000-000000000000/peers")).status()).toBe(404);
  await ctx.dispose();
});

test("the Peers tab in the UI shows the redaction notice for a torrent", async ({ page }) => {
  const { ctx, csrf } = await apiSession();
  const name = `ui-peers-${Date.now()}.bin`;
  const tor = await ctx.post("v1/protocols/torrent", {
    headers: { Origin: ORIGIN, "X-Downdeck-CSRF": csrf },
    data: { magnet_or_torrent_b64: tinyTorrent(name).toString("base64") },
  });
  expect(tor.status()).toBeLessThan(300);
  await ctx.dispose();
  await signIn(page);
  const row = page.getByRole("row", { name: new RegExp(name.split(".")[0]) });
  await expect(row).toBeVisible({ timeout: 20_000 });
  await row.click();
  await page.getByRole("tab", { name: "Peers" }).click();
  await expect(page.getByText(/Peer addresses are only visible to local clients/)).toBeVisible();
});

// -------------------------------------------------------------------------------------------
// S7.8: installable, and the same files work wherever the page is
// -------------------------------------------------------------------------------------------

/** Width and height from a PNG header, or null for anything else. */
const pngSize = (raw) => (raw.readUInt32BE(0) === 0x89504e47 ? `${raw.readUInt32BE(16)}x${raw.readUInt32BE(20)}` : null);

test("the manifest and its icons load beside the page and there is no service worker", async ({ page, browserName }) => {
  const violations = watchCsp(page);
  await page.goto("./");
  const href = await page.evaluate(() => document.querySelector('link[rel="manifest"]').href);
  expect(href).toBe(`${PAGE}manifest.webmanifest`);
  const res = await page.request.get(href);
  expect(res.status()).toBe(200);
  expect(res.headers()["content-type"]).toBe("application/manifest+json");
  const manifest = await res.json();
  expect(new URL(manifest.start_url, href).href).toBe(PAGE);
  expect(new URL(manifest.scope, href).href).toBe(PAGE);
  for (const icon of manifest.icons) {
    const file = await page.request.get(new URL(icon.src, href).href);
    expect(file.headers()["content-type"]).toBe("image/png");
    expect(pngSize(await file.body())).toBe(icon.sizes);
  }
  // `getRegistrations` may itself be unavailable, which is just as good.
  const workers = await page.evaluate(async () => (await navigator.serviceWorker?.getRegistrations())?.length ?? 0);
  expect(workers).toBe(0);
  expect(violations).toEqual([]);
  console.log(`S7.8 ${MODE} ${browserName}: manifest ${href}, ${manifest.icons.length} icons, 0 service workers`);
});

test("Chromium itself reads the manifest under the CSP and finds nothing that prevents installation", async ({ browserName, playwright }) => {
  test.skip(browserName !== "chromium", "Firefox for desktop does not install web apps");
  // Every Playwright context is like a private window, where Chromium offers no installation. A
  // browser with a profile does.
  const context = await playwright.chromium.launchPersistentContext("", { ignoreHTTPSErrors: true, channel: "chromium" });
  try {
    const page = context.pages()[0] ?? (await context.newPage());
    await page.goto(PAGE);
    const cdp = await context.newCDPSession(page);
    const { url, errors, data } = await cdp.send("Page.getAppManifest");
    expect(url).toBe(`${PAGE}manifest.webmanifest`);
    expect(errors).toEqual([]);
    expect(JSON.parse(data).name).toBe("Downdeck");
    // One identity for each place, so that two daemons below one host are two apps.
    const { appId } = await cdp.send("Page.getAppId");
    expect(appId).toBe(PAGE);
    const { installabilityErrors } = await cdp.send("Page.getInstallabilityErrors");
    expect(installabilityErrors).toEqual([]);
    console.log(`S7.8 ${MODE} chromium: app id ${appId}, installability errors: none`);
  } finally {
    await context.close();
  }
});

test("the sign-in form has what password managers look for", async ({ page }) => {
  await page.goto("./");
  const key = page.getByLabel("API key");
  await expect(key).toHaveAttribute("type", "password");
  await expect(key).toHaveAttribute("autocomplete", "current-password");
  await expect(page.locator('form input[autocomplete="username"]')).toBeHidden();
  await expect(page.locator('[autocomplete="off"]')).toHaveCount(0);
  await signIn(page);
  await expect(page.getByRole("toolbar", { name: "Main toolbar" })).toBeVisible();
  await expect(key).toHaveCount(0);
});

test("the address without its final slash leads to the page", async ({ page }) => {
  test.skip(MODE === "root", "there is no prefix at /");
  await page.goto(PAGE.slice(0, -1));
  expect(page.url()).toBe(PAGE);
  await expect(page.getByLabel("API key")).toBeVisible();
});
