// Phase 7 M7.1: saves streams from a local HLS server with a real daemon and no sidecar, then
// decodes each result in headless Chromium.
//   node streams.mjs --daemon <downdeck-daemon> --downdeck <downdeck> [--fixtures <dir with master.m3u8>]
// Without --fixtures, `ffmpeg` makes them (only as a test fixture generator: the daemon is
// started with an empty PATH, so it cannot run any program).
import { spawn, spawnSync } from "node:child_process";
import { createReadStream, existsSync, mkdirSync, mkdtempSync, readdirSync, rmSync, statSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join, normalize, sep } from "node:path";
import { chromium } from "@playwright/test";

const args = process.argv.slice(2);
const opt = (name) => {
  const i = args.indexOf(name);
  return i >= 0 ? args[i + 1] : undefined;
};
const daemon = opt("--daemon");
const downdeck = opt("--downdeck");
if (!daemon || !downdeck) {
  console.error("usage: node streams.mjs --daemon <downdeck-daemon> --downdeck <downdeck> [--fixtures <dir>]");
  process.exit(2);
}

const SECONDS = 12;
const dir = mkdtempSync(join(tmpdir(), "downdeck-streams-"));

const run = (cmd, argv) => {
  const r = spawnSync(cmd, argv, { encoding: "utf8", timeout: 180_000 });
  if (r.status !== 0) throw new Error(`${cmd} failed (${r.status}): ${r.stderr || r.error}`);
  return r.stdout.trim();
};

/** A test pattern and a tone as HLS: AES-128 transport stream, and clear fMP4. */
function generate(root) {
  const source = [
    "-hide_banner", "-loglevel", "error",
    "-f", "lavfi", "-i", "testsrc2=size=320x180:rate=30",
    "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000",
    "-t", String(SECONDS),
    "-c:v", "libx264", "-pix_fmt", "yuv420p", "-g", "60",
    "-c:a", "aac",
    "-f", "hls", "-hls_time", "2", "-hls_playlist_type", "vod",
  ];
  const ts = join(root, "ts");
  const fmp4 = join(root, "fmp4");
  mkdirSync(ts, { recursive: true });
  mkdirSync(fmp4, { recursive: true });
  const keyFile = join(ts, "k.key");
  writeFileSync(keyFile, Buffer.from("0123456789abcdef"));
  const keyInfo = join(root, "keyinfo");
  writeFileSync(keyInfo, `k.key\n${keyFile}\n`);
  run("ffmpeg", [...source, "-hls_key_info_file", keyInfo, join(ts, "index.m3u8")]);
  run("ffmpeg", [...source, "-hls_segment_type", "fmp4", join(fmp4, "index.m3u8")]);
  return ["ts/index.m3u8", "fmp4/index.m3u8"];
}

/** Serves files below `root`, with byte ranges. */
function serve(root) {
  const server = createServer((req, res) => {
    const path = new URL(req.url, "http://localhost").pathname;
    if (path === "/") {
      res.setHeader("content-type", "text/html");
      res.end('<!doctype html><video id="v" muted></video>');
      return;
    }
    const file = normalize(join(root, path));
    if (!file.startsWith(root + sep) || !existsSync(file)) {
      res.writeHead(404).end();
      return;
    }
    const size = statSync(file).size;
    const range = /^bytes=(\d+)-(\d*)$/.exec(req.headers.range ?? "");
    const start = range ? Number(range[1]) : 0;
    const end = Math.min(range && range[2] ? Number(range[2]) : size - 1, size - 1);
    if (start > end) {
      res.writeHead(416).end();
      return;
    }
    res.writeHead(range ? 206 : 200, {
      "content-type": file.endsWith(".mp4") ? "video/mp4" : "application/octet-stream",
      "accept-ranges": "bytes",
      "content-length": end - start + 1,
      ...(range ? { "content-range": `bytes ${start}-${end}/${size}` } : {}),
    });
    createReadStream(file, { start, end }).pipe(res);
  });
  return new Promise((resolve) => {
    server.listen(0, "127.0.0.1", () => resolve({ server, url: `http://127.0.0.1:${server.address().port}` }));
  });
}

/** Loads, seeks and plays one saved file to the end. */
async function decode(browser, base, name) {
  const page = await browser.newPage();
  await page.goto(`${base}/`);
  const result = await page.evaluate(async (src) => {
    const v = document.getElementById("v");
    const once = (event) =>
      new Promise((resolve, reject) => {
        v.addEventListener(event, resolve, { once: true });
        v.addEventListener("error", () => reject(new Error(v.error.message)), { once: true });
      });
    const loaded = once("loadedmetadata");
    v.src = src;
    await loaded;
    for (const part of [0.9, 0.5, 0]) {
      const seeked = once("seeked");
      v.currentTime = v.duration * part;
      await seeked;
    }
    const ended = once("ended");
    v.playbackRate = 4;
    await v.play();
    await ended;
    const quality = v.getVideoPlaybackQuality();
    return {
      width: v.videoWidth,
      duration: v.duration,
      frames: quality.totalVideoFrames,
      corrupted: quality.corruptedVideoFrames,
      audioBytes: v.webkitAudioDecodedByteCount,
    };
  }, `/${name}`);
  await page.close();
  return result;
}

const check = (ok, what) => {
  if (!ok) throw new Error(what);
};

let child = null;
let servers = [];
let browser = null;
let code = 1;
try {
  let fixtures = opt("--fixtures");
  let playlists = ["master.m3u8"];
  if (!fixtures) {
    fixtures = join(dir, "fixtures");
    playlists = generate(fixtures);
  }
  const out = join(dir, "out");
  const portable = join(dir, "portable");
  mkdirSync(out);
  const source = await serve(normalize(fixtures));
  const player = await serve(normalize(out));
  servers = [source.server, player.server];

  // An empty PATH: whatever the daemon does, it does without FFmpeg or yt-dlp.
  child = spawn(daemon, ["--portable", portable], {
    stdio: "ignore",
    env: { ...process.env, PATH: join(dir, "nothing"), Path: join(dir, "nothing") },
  });
  const deadline = Date.now() + 30_000;
  while (spawnSync(downdeck, ["--portable", portable, "--no-autostart", "list"]).status !== 0) {
    check(Date.now() < deadline, "the daemon did not start");
    await new Promise((r) => setTimeout(r, 100));
  }

  browser = await chromium.launch({ args: ["--autoplay-policy=no-user-gesture-required"] });
  for (const [index, playlist] of playlists.entries()) {
    const name = `saved${index}.mp4`;
    // Asynchronous, so that the fixture server can answer while the command waits.
    await new Promise((resolve, reject) => {
      const cli = spawn(
        downdeck,
        ["--portable", portable, "--no-autostart", "stream", "add", `${source.url}/${playlist}`,
          "--allow-private-network", "--dir", out, "--filename", name, "--wait"],
        { stdio: "inherit", timeout: 180_000 },
      );
      cli.on("exit", (status) => (status === 0 ? resolve() : reject(new Error(`stream add ${playlist}: ${status}`))));
      cli.on("error", reject);
    });
    const got = await decode(browser, player.url, name);
    console.log(`${playlist}: ${JSON.stringify(got)}`);
    check(got.width > 0, "no picture");
    check(got.frames > 0 && got.corrupted === 0, "frames did not decode cleanly");
    check(got.audioBytes > 0, "no sound decoded");
    if (!opt("--fixtures")) {
      check(got.width === 320, `width ${got.width}`);
      check(Math.abs(got.duration - SECONDS) < 0.2, `duration ${got.duration}`);
    }
  }
  const left = readdirSync(out).filter((n) => !n.endsWith(".mp4"));
  check(left.length === 0, `left behind: ${left}`);
  console.log(`Chromium ${browser.version()}: ${playlists.length} stream(s) saved and decoded`);
  code = 0;
} catch (error) {
  console.error(error.message);
} finally {
  await browser?.close();
  child?.kill();
  for (const s of servers) s.close();
  await new Promise((r) => setTimeout(r, 500));
  rmSync(dir, { recursive: true, force: true, maxRetries: 10, retryDelay: 200 });
}
process.exit(code);
