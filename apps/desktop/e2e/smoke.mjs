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
async function check(name, options, run) {
  const { width = 1200, height = 760, path = "index.html", forcedColors, reducedMotion, ...mock } = options;
  const page = await browser.newPage({ viewport: { width, height }, forcedColors, reducedMotion });
  // A busy computer can keep a page waiting for more than ten seconds.
  page.setDefaultTimeout(30_000);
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

/** Words and icons of buttons that cannot be told from what is behind them, measured in the picture. */
async function illegible(page, scope = "body") {
  const parts = await page.evaluate((selector) => {
    const found = [];
    for (const el of document.querySelector(selector).querySelectorAll("button:not(:disabled)")) {
      if (!el.checkVisibility()) continue;
      const name = el.getAttribute("aria-label") ?? el.textContent.trim();
      const walk = document.createTreeWalker(el, NodeFilter.SHOW_TEXT);
      const range = document.createRange();
      while (walk.nextNode()) {
        if (!walk.currentNode.data.trim()) continue;
        range.selectNodeContents(walk.currentNode);
        found.push([`${name}: text`, range.getBoundingClientRect(), 4.5]);
      }
      for (const icon of el.querySelectorAll("svg.icon")) found.push([`${name}: icon`, icon.getBoundingClientRect(), 3]);
    }
    // A pixel less on each side, so that a border or the next colour does not count.
    return found.map(([what, r, min]) => ({ what, min, box: [r.x + 1, r.y + 1, r.width - 2, r.height - 2].map(Math.round) }));
  }, scope);
  assert(parts.length > 0, "there is something to measure");
  const png = (await page.screenshot()).toString("base64");
  const reader = await browser.newPage();
  const bad = await reader.evaluate(
    async ([source, list]) => {
      const image = await createImageBitmap(await (await fetch(`data:image/png;base64,${source}`)).blob());
      const context = new OffscreenCanvas(image.width, image.height).getContext("2d");
      context.drawImage(image, 0, 0);
      const channel = (v) => (v <= 10 ? v / 255 / 12.92 : ((v / 255 + 0.055) / 1.055) ** 2.4);
      return list.flatMap(({ what, min, box }) => {
        const { data } = context.getImageData(...box);
        let [low, high] = [1, 0];
        for (let i = 0; i < data.length; i += 4) {
          const light = 0.2126 * channel(data[i]) + 0.7152 * channel(data[i + 1]) + 0.0722 * channel(data[i + 2]);
          [low, high] = [Math.min(low, light), Math.max(high, light)];
        }
        const ratio = (high + 0.05) / (low + 0.05);
        return ratio < min ? [`${what} ${ratio.toFixed(1)}:1`] : [];
      });
    },
    [png, parts],
  );
  await reader.close();
  return bad;
}

/** Goes on with Tab and returns the controls that do not show that they have the focus. */
async function withoutRing(page, steps) {
  const found = new Set();
  for (let i = 0; i < steps; i += 1) {
    await page.keyboard.press("Tab");
    const missing = await page.evaluate(() => {
      const el = document.activeElement;
      if (!el || el === document.body) return null;
      // A field may leave the ring to the box around it, or to a line below that box.
      const probe = document.body.appendChild(document.createElement("i"));
      probe.style.color = "var(--focus-ring)";
      const ring = getComputedStyle(probe).color;
      probe.remove();
      for (const part of [el, el.parentElement]) {
        const { outlineStyle, outlineWidth, borderBottomWidth, borderBottomColor } = getComputedStyle(part);
        if (outlineStyle !== "none" && parseFloat(outlineWidth) >= 2) return null;
        if (borderBottomColor === ring && parseFloat(borderBottomWidth) >= 2) return null;
      }
      return el.getAttribute("aria-label") ?? (el.textContent.trim() || el.outerHTML.slice(0, 80));
    });
    if (missing) found.add(missing);
  }
  return [...found];
}

/** Parts of the page that would still move. */
const moving = (page) =>
  page.evaluate(() =>
    [...document.querySelectorAll("*")]
      .filter((el) => {
        const { transitionDuration, animationName, animationDuration } = getComputedStyle(el);
        const longest = (list) => Math.max(...list.split(",").map(parseFloat));
        return longest(transitionDuration) > 0.01 || (animationName !== "none" && longest(animationDuration) > 0.01);
      })
      .map((el) => `${el.tagName}.${el.getAttribute("class")}`),
  );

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
        const list = await page.getByRole("grid").evaluate((el) => {
          const state = [...el.querySelectorAll(".status-cell")].find((c) => c.textContent.includes("Failed"));
          return { wide: el.scrollWidth - el.clientWidth, state: state.getBoundingClientRect().right };
        });
        assert.equal(list.wide, 0, "the list scrolls sideways");
        assert(list.state <= width, "the state of a download is in the window");
        await page.getByText("The server does not have this file (HTTP 404)").waitFor();
        await page.getByText("File missing").waitFor();
        await page.getByRole("region", { name: "First steps" }).getByRole("button", { name: "Add extension" }).waitFor();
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
  check("focus ring and reduced motion", { reducedMotion: "reduce" }, async (page) => {
    await page.getByRole("grid").waitFor();
    assert.deepEqual(await moving(page), []);
    assert.deepEqual(await withoutRing(page, 40), []);
    await page.keyboard.press("Control+k");
    await page.getByRole("dialog").waitFor();
    assert.deepEqual(await withoutRing(page, 6), []);
    await page.keyboard.press("Escape");
    for (const [opener, dialog] of [["Add", "Add download"], ["Settings", "Settings"]]) {
      await button(page, opener).click();
      await page.getByRole("dialog", { name: dialog }).waitFor();
      assert.deepEqual(await moving(page), [], dialog);
      assert.deepEqual(await withoutRing(page, 25), [], dialog);
      await page.keyboard.press("Escape");
    }
  }),
);

jobs.push(() =>
  check("forced colours", { forcedColors: "active" }, async (page, shoot) => {
    await page.getByText("holiday-photos.zip").click();
    await button(page, "Settings").hover();
    assert.deepEqual(await illegible(page), []);
    await shoot("list");
    await page.getByRole("grid").press("Shift+Delete");
    await page.getByRole("alertdialog").waitFor();
    await page.evaluate(() => Promise.all(document.getAnimations().map((a) => a.finished)));
    assert.deepEqual(await illegible(page, '[role="alertdialog"]'), []);
    await shoot("delete");
  }),
);

jobs.push(() =>
  check("smart add", {}, async (page, shoot) => {
    await button(page, "Add").click();
    const dialog = page.getByRole("dialog", { name: "Add download" });
    const input = dialog.getByLabel("Links");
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
  "General",
  "Speed and network",
  "Rules and automation",
  "Browser and video",
  "Security",
  "Other computers",
  "About",
];
for (const [theme, width] of [
  ["light", 1200],
  ["dark", 720],
]) {
  jobs.push(() =>
    check(`settings ${theme} ${width}`, { theme, width, browserWorks: true }, async (page, shoot) => {
      await button(page, "Settings").click();
      const dialog = page.getByRole("dialog", { name: "Settings" });
      const nav = dialog.getByRole("navigation", { name: "Settings sections" });
      assert.deepEqual((await nav.getByRole("button").allInnerTexts()).map((t) => t.trim()), SECTIONS);
      for (const name of SECTIONS) {
        await nav.getByRole("button", { name, exact: true }).click();
        const section = dialog.getByRole("region", { name, exact: true });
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
  jobs.push(() =>
    check(`extension guide ${theme} ${width}`, { theme, width }, async (page, shoot) => {
      await button(page, "Add extension").click();
      await page.getByRole("button", { name: "Add extension to Edge" }).click();
      const guide = page.getByRole("dialog", { name: "Add Downdeck to Edge" });
      await guide.getByRole("button", { name: "Show folder" }).click();
      await guide.getByText("Load unpacked").waitFor();
      await shoot("guide");
      const cut = await guide.evaluate((el) => {
        const content = el.querySelector(".content");
        return content.scrollWidth - content.clientWidth;
      });
      assert.equal(cut, 0, "the guide scrolls sideways");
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
      const inspector = page.getByRole("complementary", { name: "Download details" });
      const open = async (file) => {
        // A double click opens a complete file, so the details come from the menu.
        await page.getByText(file).first().click({ button: "right" });
        await page.getByRole("menuitem", { name: "Details" }).click();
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
      await inspector.getByText("Receipt", { exact: true }).click();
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
    { theme: "dark", width: 280, height: 184, path: "drop-basket.html" },
    async (page, shoot) => {
      const basket = page.getByRole("region", { name: "Floating drop basket" });
      await basket.getByText("annual-report-2026.pdf").waitFor();
      assert.equal(await basket.getByRole("listitem").count(), 5);
      const last = await basket.getByRole("listitem").last().boundingBox();
      assert(last.y + last.height <= 184, `all five downloads are visible: ${last.y + last.height}`);
      const font = await basket.evaluate((el) => getComputedStyle(el).fontFamily);
      assert.match(font, /^"?Manrope/);
      assert.equal(await basket.locator("header[data-tauri-drag-region]").count(), 1);
      const theme = () => page.evaluate(() => document.documentElement.dataset.theme);
      assert.equal(await theme(), "dark", "the basket has the theme of the main window");
      await shoot("basket");
      await page.evaluate(() => window.__emit("theme-changed", "light"));
      assert.equal(await theme(), "light", "the basket follows a new theme at once");
      await page.keyboard.press("Escape");
      const calls = await page.evaluate(() => window.__calls.map((c) => c.cmd));
      assert(calls.includes("close_drop_basket"), "Escape closes the basket");
    },
  ),
);

for (const theme of ["light", "dark"]) {
  jobs.push(() =>
    check(
      `save window, ${theme}`,
      { theme, width: 460, height: 330, path: "save.html" },
      async (page, shoot) => {
        const form = page.getByRole("form", { name: "Save download" });
        await form.getByRole("textbox", { name: "File name" }).waitFor();
        await form.getByRole("button", { name: "Browse…" }).click();
        await form.getByText("E:\\Archive", { exact: true }).waitFor();
        const save = form.getByRole("button", { name: "Save", exact: true });
        const box = await save.boundingBox();
        assert(box.y + box.height <= 330, "the answer is visible without scrolling");
        await shoot("save");
        await save.click();
        const calls = await page.evaluate(() => window.__calls);
        const { args } = calls.find((c) => c.cmd === "finish_save_prompt").args;
        assert.equal(args.folder, "picked", "no path is sent");
      },
    ),
  );
}

jobs.push(() =>
  check("save window, archive", { width: 460, height: 396, path: "save.html", saveArchive: true }, async (page, shoot) => {
    const form = page.getByRole("form", { name: "Save download" });
    await form.getByRole("checkbox", { name: "Extract", exact: true }).check();
    await form.getByLabel("Password of the archive").fill("open-sesame");
    const save = form.getByRole("button", { name: "Save", exact: true });
    const box = await save.boundingBox();
    assert(box.y + box.height <= 396, "the answer is visible without scrolling");
    await shoot("save-archive");
    await save.click();
    const calls = await page.evaluate(() => window.__calls);
    const { args } = calls.find((c) => c.cmd === "finish_save_prompt").args;
    assert.deepEqual(
      args.items.map(({ extract, password }) => [extract, password]),
      [[true, "open-sesame"]],
    );
  }),
);

/** Gives the page the height that it asked for, like the real window does, and tells that height. */
async function fitWindow(page) {
  const wanted = () =>
    page.evaluate(() => window.__calls.findLast((c) => c.cmd === "arrange_progress_window")?.args.args.height);
  await page.waitForFunction(() => window.__calls.some((c) => c.cmd === "arrange_progress_window"));
  await page.evaluate(() => new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done))));
  const height = Math.min(await wanted(), 620);
  await page.setViewportSize({ width: 460, height });
  return height;
}
const pace = (id, downloadedBytes, totalBytes) => ({
  globalBps: 12_400_000,
  items: [{ id, downloadedBytes, totalBytes, speedBps: 12_400_000, etaSecs: 34, activeWorkers: 8 }],
});

for (const [name, options, expected] of [
  ["one, light", { theme: "light", progress: ["r1"] }, "42% of ubuntu-26.04-desktop-amd64.iso"],
  ["one, dark", { theme: "dark", progress: ["r1"], canContinue: false }, "42% of ubuntu-26.04-desktop-amd64.iso"],
  ["one, forced colours", { progress: ["r1"], forcedColors: "active" }, "42% of ubuntu-26.04-desktop-amd64.iso"],
  ["several, light", { theme: "light", progress: ["r1", "r2", "r5", "r6"] }, "70% of 2 downloads"],
  ["several, dark", { theme: "dark", progress: ["r1", "r2", "r5", "r6"] }, "70% of 2 downloads"],
  ["paused", { progress: ["r5"] }, "Paused: annual-report-2026.pdf"],
  ["failed", { theme: "dark", progress: ["r10"] }, "Stopped: broken-mirror.deb"],
  ["link expired", { progress: ["r9"] }, "Stopped: expired-link.tar.zst"],
  ["complete", { progress: ["r6"] }, "Complete: holiday-photos.zip"],
  ["complete, dark", { theme: "dark", progress: ["r6"] }, "Complete: holiday-photos.zip"],
]) {
  jobs.push(() =>
    check(`progress window, ${name}`, { width: 460, height: 292, path: "progress.html", ...options }, async (page, shoot) => {
      await page.getByRole("switch", { name: "Close when done" }).waitFor();
      if (options.progress[0] === "r1") {
        await page.evaluate((p) => window.__emit("progress", p), pace("r1", 312_475_648, 734_003_200));
        await page.getByRole("button", { name: "8 connections" }).waitFor();
      }
      const fits = async (part) => {
        const height = await fitWindow(page);
        assert.deepEqual(await clipped(page), [], `${part}: nothing is cut off`);
        const scrolls = await page.evaluate(() => {
          const main = document.querySelector("main");
          return main.scrollHeight - main.clientHeight;
        });
        assert(scrolls <= 0 || height === 620, `${part}: no scroll bar below the largest height (${scrolls})`);
        // What is scrolled out of sight cannot be measured.
        const seen = scrolls > 0 ? ".options" : "body";
        if (options.forcedColors !== "active") assert.deepEqual(await illegible(page, seen), [], `${part}: legible`);
        await shoot(part);
      };
      await fits("window");
      const title = await page.evaluate(
        () => window.__calls.findLast((c) => c.cmd === "arrange_progress_window").args.args.title,
      );
      assert.equal(title, expected);
      const more = page.getByRole("button", { name: /^(8 connections|Details)$/ });
      if (await more.count()) {
        await more.click();
        await fits("details");
      }
      assert.deepEqual(await withoutRing(page, 8), [], "the focus is visible");
      await page.keyboard.press("Escape");
      const calls = await page.evaluate(() => window.__calls);
      assert.deepEqual(calls.findLast((c) => c.cmd === "dismiss_progress").args.args, { id: null });
    }),
  );
}

const NIGHT = { id: "night", name: "Night", maxConcurrent: 1, maxBps: null, startHour: 23, endHour: 7, enabled: true };
for (const [theme, width, forcedColors] of [
  ["light", 720, "none"],
  ["dark", 1200, "none"],
  ["light", 1200, "active"],
]) {
  const look = forcedColors === "active" ? "forced colours" : `${theme} ${width}`;
  jobs.push(() =>
    check(`what a file can become, ${look}`, { theme, width, forcedColors, queues: [NIGHT] }, async (page, shoot) => {
      const fits = async (name, scope) => {
        await page.evaluate(() => Promise.all(document.getAnimations().map((a) => a.finished)));
        assert.deepEqual(await clipped(page, scope), [], name);
        if (forcedColors === "active") assert.deepEqual(await illegible(page, scope), [], name);
        await shoot(name);
      };
      const choose = async (file, item) => {
        await page.getByText(file).first().click({ button: "right" });
        await page.getByRole("menuitem", { name: item, exact: true }).click();
        await page.getByRole("dialog").waitFor();
      };
      await choose("holiday-photos.zip", "Extract…");
      await page.getByLabel(/^Password/).fill("open-sesame");
      await fits("extract", '[role="dialog"]');
      await page.keyboard.press("Escape");
      await choose("ubuntu-26.04-desktop-amd64.iso", "Move to queue…");
      await fits("queue", '[role="dialog"]');
      await page.keyboard.press("Escape");
      const emit = (event) => page.evaluate((e) => window.__emit("download-event", e), event);
      await emit({ type: "completed", id: "r2", totalBytes: 4_831_838_208, blake3Hex: "ab".repeat(32) });
      await choose("conference-keynote-2160p.mkv", "Convert or cut…");
      await page.getByText("Only a part").click();
      await fits("convert", '[role="dialog"]');
      await page.keyboard.press("Escape");
      await emit({ type: "actions_changed", id: "r2", status: "running", message: "Making keynote.mp3, 45 %" });
      await page.getByText("Converting 45%").waitFor();
      await emit({ type: "actions_changed", id: "r6", status: "needs_password", message: "This archive needs a password" });
      await page.getByRole("button", { name: "Enter password…" }).waitFor();
      await page.getByRole("grid").getByText("Needs its password to be extracted.").waitFor();
      await fits("list with a question");
    }),
  );
  jobs.push(() =>
    check(
      `start screen, ${look}`,
      { theme, width, forcedColors, empty: true, helpers: "none", browserWorks: true, prefs: { welcomeSeen: false } },
      async (page, shoot) => {
        const start = page.getByRole("dialog");
        await start.waitFor();
        await page.evaluate(() => Promise.all(document.getAnimations().map((a) => a.finished)));
        assert.deepEqual(await clipped(page, '[role="dialog"]'), []);
        if (forcedColors === "active") assert.deepEqual(await illegible(page, '[role="dialog"]'), []);
        await shoot("start");
      },
    ),
  );
}

// A few at a time: every page has its own state.
const LANES = 4;
const queue = jobs.values();
await Promise.all(Array.from({ length: LANES }, async () => {
  for (const job of queue) await job();
}));
await browser.close();
server.close();
