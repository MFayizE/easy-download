// Opens the built interface in Chromium with a mocked backend and checks what unit tests cannot see:
// real layout, real focus order, the Content-Security-Policy and both themes.
//
//   npm run build && node e2e/smoke.mjs [--shots <folder>]
//
// Playwright comes from `apps/web/e2e` (`npm ci` there), so that both suites use one pinned version
// and this package gets no new dependency.
import assert from "node:assert/strict";
import { mkdirSync, readFileSync } from "node:fs";
import { createServer } from "node:http";
import { createRequire } from "node:module";
import { extname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { mockTauri } from "./mock.mjs";

const HERE = fileURLToPath(new URL(".", import.meta.url));
const DIST = join(HERE, "../dist");
const { chromium } = createRequire(join(HERE, "../../web/e2e/package.json"))("@playwright/test");
const shots = process.argv.includes("--shots")
  ? resolve(process.argv[process.argv.indexOf("--shots") + 1])
  : null;
if (shots) mkdirSync(shots, { recursive: true });

const { csp } = JSON.parse(readFileSync(join(HERE, "../src-tauri/tauri.conf.json"), "utf8")).app
  .security;
const TYPES = {
  ".html": "text/html",
  ".js": "text/javascript",
  ".css": "text/css",
  ".woff2": "font/woff2",
  ".svg": "image/svg+xml",
  ".png": "image/png",
  ".txt": "text/plain",
};
const server = createServer((req, res) => {
  const path = resolve(join(DIST, new URL(req.url, "http://x").pathname));
  try {
    assert(path.startsWith(resolve(DIST)));
    const body = readFileSync(path);
    res.writeHead(200, {
      "Content-Type": TYPES[extname(path)] ?? "application/octet-stream",
      "Content-Security-Policy": csp,
    });
    res.end(body);
  } catch {
    res.writeHead(404).end();
  }
});
await new Promise((done) => server.listen(0, "127.0.0.1", done));
const origin = `http://127.0.0.1:${server.address().port}`;
const browser = await chromium.launch();

/** Opens a page of its own and fails if the console or the policy had anything to say. */
async function check(name, { width = 1200, height = 760, path = "index.html", ...mock }, run) {
  const page = await browser.newPage({ viewport: { width, height } });
  page.setDefaultTimeout(10_000);
  const complaints = [];
  page.on("console", (m) => {
    if (["error", "warning"].includes(m.type())) complaints.push(`${m.type()}: ${m.text()}`);
  });
  page.on("pageerror", (e) => complaints.push(`exception: ${e.message}`));
  page.on("requestfailed", (r) => complaints.push(`request failed: ${r.url()}`));
  await page.addInitScript(mockTauri, mock);
  try {
    await page.goto(`${origin}/${path}`);
    await run(page, (part) => shot(page, `${name}-${part}`));
    assert.deepEqual(complaints, [], "the console must be empty");
    console.log(`ok   ${name}`);
  } catch (err) {
    process.exitCode = 1;
    console.error(`FAIL ${name}\n${err.stack}\n${complaints.join("\n")}`);
    if (shots) await shot(page, `${name}-FAIL`);
  } finally {
    await page.close();
  }
}

async function shot(page, name) {
  if (shots) await page.screenshot({ path: join(shots, `${name.replaceAll(" ", "_")}.png`) });
}

/** Controls whose text or edge is cut off, or that lie outside of the window. */
function clipped(page, scope = "body") {
  return page.evaluate((selector) => {
    const found = [];
    const root = document.querySelector(selector);
    if (document.documentElement.scrollWidth > window.innerWidth) found.push("the page scrolls sideways");
    for (const el of root.querySelectorAll("button, input, select, textarea, a[href], summary")) {
      if (!el.checkVisibility() || el.closest('[role="grid"], .sr-only')) continue;
      const box = el.getBoundingClientRect();
      const name = el.getAttribute("aria-label") ?? el.textContent.trim().slice(0, 40) ?? el.tagName;
      if (box.left < -0.5 || box.right > window.innerWidth + 0.5) found.push(`${name}: outside`);
      if (el.tagName === "BUTTON" && el.scrollWidth > el.clientWidth + 1) found.push(`${name}: cut`);
    }
    return found;
  }, scope);
}

/** Tab goes round inside the dialog and Escape gives the focus back to `opener`. */
async function trapsFocus(page, name, opener) {
  const dialog = page.getByRole("dialog", { name });
  await dialog.waitFor();
  const inside = () => dialog.evaluate((el) => el.contains(document.activeElement));
  assert(await inside(), `${name}: the focus starts inside`);
  const steps = 60;
  for (let i = 0; i < steps; i += 1) {
    await page.keyboard.press(i < steps / 2 ? "Tab" : "Shift+Tab");
    assert(await inside(), `${name}: the focus left the dialog at step ${i}`);
  }
  await page.keyboard.press("Escape");
  await dialog.waitFor({ state: "detached" });
  assert(await opener.evaluate((el) => el === document.activeElement), `${name}: focus comes back`);
}

const button = (page, name) => page.getByRole("button", { name, exact: true });

const jobs = [];
for (const theme of ["light", "dark"]) {
  for (const width of [720, 1200]) {
    jobs.push(() =>
      check(`list ${theme} ${width}`, { theme, width }, async (page, shoot) => {
        await page.getByText("ubuntu-26.04-desktop-amd64.iso").waitFor();
        assert.deepEqual(await clipped(page), []);
        await shoot("list");
        await page.getByText("conference-keynote-2160p.mkv").click();
        await page.getByRole("group", { name: "Selected downloads" }).waitFor();
        assert.deepEqual(await clipped(page), []);
        await page.getByText("holiday-photos.zip").click({ modifiers: ["Control"] });
        await page.getByText("holiday-photos.zip").click({ button: "right" });
        await page.getByRole("menu").waitFor();
        assert.deepEqual(await clipped(page), []);
        await shoot("menu");
      }),
    );
    jobs.push(() =>
      check(`empty ${theme} ${width}`, { theme, width, empty: true }, async (page, shoot) => {
        await page.getByRole("region", { name: "First steps" }).waitFor();
        assert.deepEqual(await clipped(page), []);
        await shoot("empty");
      }),
    );
  }
}

jobs.push(() =>
  check("focus", {}, async (page, shoot) => {
    const grid = page.getByRole("grid");
    await grid.waitFor();
    const add = button(page, "Add");
    await add.click();
    await trapsFocus(page, "Add download", add);
    const settings = button(page, "Settings");
    await settings.click();
    await page.getByRole("dialog", { name: "Settings" }).waitFor();
    await trapsFocus(page, "Settings", settings);
    await grid.focus();
    await page.keyboard.press("F1");
    await page.getByRole("dialog", { name: "Keyboard shortcuts" }).waitFor();
    await shoot("shortcuts");
    await trapsFocus(page, "Keyboard shortcuts", grid);
  }),
);

jobs.push(() =>
  check("smart add", {}, async (page, shoot) => {
    await button(page, "Add").click();
    const dialog = page.getByRole("dialog", { name: "Add download" });
    const input = dialog.getByLabel("Links, a magnet link or a curl command");
    const says = async (text, badge) => {
      await input.fill(text);
      await dialog.getByText(badge, { exact: true }).waitFor();
    };
    await says("https://example.com/a.zip", "Link");
    await dialog.getByText("Advanced").click();
    await dialog.getByLabel(/Expected checksum/).waitFor();
    await dialog.getByLabel(/Allowed hosts/).waitFor();
    assert.deepEqual(await clipped(page, '[role="dialog"]'), []);
    await shoot("link");
    await says("magnet:?xt=urn:btih:0123", "Magnet link");
    assert.equal(await dialog.getByLabel(/Expected checksum|Allowed hosts/).count(), 0);
    await says("https://a.test/1\nhttps://b.test/2\nnope", "2 links, 1 not usable");
    await says("curl 'https://example.com/a'", "curl command");
    await button(page, "Read command").click();
    await dialog.getByText(/nothing has been added yet/).waitFor();
    await shoot("curl");
    await says("https://example.com/live/index.m3u8", "Video stream");
    await dialog.getByRole("button", { name: "Inspect stream" }).click();
    await dialog.getByLabel("Video quality").selectOption({ label: "720p · 2.5 Mbit/s · avc1" });
    await shoot("stream");
    await dialog.getByRole("button", { name: "Add download" }).click();
    await dialog.waitFor({ state: "detached" });
    const calls = await page.evaluate(() => window.__calls);
    assert.equal(calls.find((c) => c.cmd === "enqueue_stream")?.args.args.variantId, 1);
    assert(!calls.some((c) => c.cmd === "add_url"), "a command is never added by itself");
  }),
);

const SECTIONS = [
  "General & Appearance",
  "Network & Speed",
  "Routing & Automation",
  "Browser & Media",
  "Security & Trust",
  "Saved Remotes",
  "About Downdeck",
];
for (const [theme, width] of [
  ["light", 1200],
  ["dark", 720],
]) {
  jobs.push(() =>
    check(`settings ${theme} ${width}`, { theme, width }, async (page, shoot) => {
      await button(page, "Settings").click();
      const dialog = page.getByRole("dialog", { name: "Settings" });
      const nav = dialog.getByRole("navigation", { name: "Settings sections" });
      assert.deepEqual((await nav.getByRole("button").allInnerTexts()).map((t) => t.trim()), SECTIONS);
      for (const name of SECTIONS) {
        await nav.getByRole("button", { name }).click();
        const section = dialog.getByRole("region", { name });
        await section.waitFor();
        await page.waitForLoadState("networkidle");
        assert.deepEqual(await clipped(page, '[role="dialog"]'), [], name);
        const wide = await section.evaluate((el) => {
          const box = el.parentElement;
          return box.scrollWidth - box.clientWidth;
        });
        assert.equal(wide, 0, `${name} scrolls sideways`);
        await shoot(name);
      }
      const search = dialog.getByRole("searchbox", { name: "Search settings" });
      await search.fill("synchronous");
      await search.press("Enter");
      const setting = dialog.getByRole("checkbox", { name: /synchronous=FULL/ });
      await setting.waitFor();
      assert(await setting.evaluate((el) => el === document.activeElement), "goes to the setting");
      await shoot("found");
      await search.fill("receipt");
      await search.press("Escape");
      assert.equal(await search.inputValue(), "", "Escape clears the search first");
      await search.press("Escape");
      await dialog.waitFor({ state: "hidden" });
    }),
  );
}

for (const [theme, width, drawerDock] of [
  ["light", 1200, "bottom"],
  ["dark", 720, "bottom"],
  ["light", 720, "right"],
  ["dark", 1440, "right"],
]) {
  const prefs = { drawerDock, drawerOpen: false };
  jobs.push(() =>
    check(`inspector ${theme} ${width} ${drawerDock}`, { theme, width, prefs }, async (page, shoot) => {
      const inspector = page.getByRole("complementary", { name: "Download inspector" });
      const open = async (file) => {
        await page.getByText(file).first().dblclick();
        await inspector.getByText(file).first().waitFor();
        assert.deepEqual(await clipped(page), [], file);
      };
      const tabs = () => inspector.getByRole("tab").allInnerTexts();
      await open("ubuntu-26.04-desktop-amd64.iso");
      assert.deepEqual(await tabs(), ["Overview", "Segments", "Log"]);
      await inspector.getByRole("region", { name: "Why is this slow?" }).waitFor();
      await shoot("overview");
      await inspector.getByRole("tab", { name: "Overview" }).press("ArrowRight");
      await inspector.getByRole("tab", { name: "Segments", selected: true }).waitFor();
      await shoot("segments");
      await inspector.getByRole("tab", { name: "Log" }).click();
      await inspector.getByText(/No events recorded/).waitFor();

      await open("debian-13-netinst");
      assert.deepEqual(await tabs(), ["Overview", "Segments", "Peers", "Log"]);
      await inspector.getByRole("tab", { name: "Peers" }).click();
      await inspector.getByText(/192\.0\.2\.7:6881/).waitFor();

      await open("holiday-photos.zip");
      await inspector.getByRole("button", { name: "Verify receipt…" }).click();
      await inspector.getByText("Valid", { exact: true }).waitFor();
      await inspector.getByRole("button", { name: "More" }).click();
      await page.getByRole("menuitem", { name: "Delete file…" }).waitFor();
      await shoot("done");
      const calls = await page.evaluate(() => window.__calls);
      const call = calls.find((c) => c.cmd === "verify_receipt_file");
      assert.deepEqual(call.args, { args: { checkFile: true } }, "no path is sent");
    }),
  );
}

jobs.push(() =>
  check(
    "drop basket",
    { width: 280, height: 184, path: "drop-basket.html" },
    async (page, shoot) => {
      const basket = page.getByRole("region", { name: "Floating drop basket" });
      await basket.getByText("annual-report-2026.pdf").waitFor();
      assert.equal(await basket.getByRole("listitem").count(), 5);
      const last = await basket.getByRole("listitem").last().boundingBox();
      assert(last.y + last.height <= 184, `all five downloads are visible: ${last.y + last.height}`);
      const font = await basket.evaluate((el) => getComputedStyle(el).fontFamily);
      assert.match(font, /^"?Manrope/);
      assert.equal(await basket.locator("header[data-tauri-drag-region]").count(), 1);
      await shoot("basket");
      await page.keyboard.press("Escape");
      const calls = await page.evaluate(() => window.__calls.map((c) => c.cmd));
      assert(calls.includes("close_drop_basket"), "Escape closes the basket");
    },
  ),
);

// A few at a time: every page has its own state.
const LANES = 4;
const queue = jobs.values();
await Promise.all(Array.from({ length: LANES }, async () => {
  for (const job of queue) await job();
}));
await browser.close();
server.close();
