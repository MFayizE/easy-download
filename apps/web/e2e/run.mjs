// Starts real remote+web-ui daemons (HTTPS, ephemeral cert, control + read keys), runs the Playwright
// suite against each, and always tears them down. The whole suite runs in three places (spike S7.8):
//   root   the daemon itself, at /
//   keep   below /downdeck/, behind a proxy that keeps the prefix (daemon with `--base-path /downdeck`)
//   strip  below /downdeck/, behind a proxy that removes it (daemon without a base path)
//   node run.mjs --daemon <downdeck-daemon> --downdeck <downdeck> [--project chromium|firefox] [--mode root|keep|strip]
import { spawn, spawnSync } from "node:child_process";
import { mkdtempSync, mkdirSync, readFileSync, rmSync } from "node:fs";
import { get } from "node:https";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { startProxy } from "./proxy.mjs";

const args = process.argv.slice(2);
const opt = (name) => {
  const i = args.indexOf(name);
  return i >= 0 ? args[i + 1] : undefined;
};
const daemon = opt("--daemon");
const downdeck = opt("--downdeck");
const project = opt("--project");
const modes = opt("--mode") ? [opt("--mode")] : ["root", "keep", "strip"];
if (!daemon || !downdeck || modes.some((m) => !["root", "keep", "strip"].includes(m))) {
  console.error("usage: node run.mjs --daemon <downdeck-daemon> --downdeck <downdeck> [--project chromium|firefox] [--mode root|keep|strip]");
  process.exit(2);
}

const freePort = () =>
  new Promise((resolve, reject) => {
    const s = createServer();
    s.listen(0, "127.0.0.1", () => {
      const { port } = s.address();
      s.close(() => resolve(port));
    });
    s.on("error", reject);
  });

const run = (cmd, argv) => {
  const r = spawnSync(cmd, argv, { encoding: "utf8" });
  if (r.status !== 0) throw new Error(`${cmd} ${argv.join(" ")} failed: ${r.stderr}`);
  return r.stdout.trim();
};

const PREFIX = "/downdeck";

/** Runs the suite in one place and returns whether it passed. Output is printed at the end. */
async function runMode(mode) {
  const dir = mkdtempSync(join(tmpdir(), `downdeck-e2e-${mode}-`));
  let child = null;
  let proxy = null;
  let log = "";
  let output = "";
  let ok = false;
  try {
    const cert = join(dir, "cert.pem");
    const key = join(dir, "key.pem");
    run(downdeck, ["remote", "cert", "generate", "--out-cert", cert, "--out-key", key]);
    const pem = { cert: readFileSync(cert), key: readFileSync(key) };
    const portable = join(dir, "portable");
    mkdirSync(join(dir, "dest-root"), { recursive: true });
    const control = run(daemon, ["--portable", portable, "remote-key", "create", "--label", "e2e-control", "--scope", "control"]);
    const read = run(daemon, ["--portable", portable, "remote-key", "create", "--label", "e2e-read", "--scope", "read"]);
    const port = await freePort();
    if (mode !== "root") proxy = await startProxy({ prefix: PREFIX, strip: mode === "strip", target: port, ...pem });
    const origin = `https://localhost:${proxy?.port ?? port}`;
    const url = `${origin}${proxy ? PREFIX : ""}/`;
    // A name of its own, like a second daemon on this host would need.
    const suffix = mode === "root" ? [] : ["--cookie-suffix", mode];
    child = spawn(
      daemon,
      [
        "--portable", portable,
        "--listen-remote", `127.0.0.1:${port}`,
        "--tls-cert", cert,
        "--tls-key", key,
        "--public-origin", origin,
        "--remote-dest-root", join(dir, "dest-root"),
        ...(mode === "keep" ? ["--base-path", PREFIX] : []),
        ...suffix,
      ],
      { stdio: ["ignore", "pipe", "pipe"] },
    );
    child.stdout.on("data", (d) => (log += d));
    child.stderr.on("data", (d) => (log += d));

    // Wait for readiness (TLS up and the shell served), with the ephemeral certificate as the root.
    const deadline = Date.now() + 60_000;
    while ((await status(url, pem.cert)) !== 200) {
      if (Date.now() > deadline) throw new Error(`daemon never became ready:\n${log}`);
      await new Promise((r) => setTimeout(r, 200));
    }

    const env = {
      ...process.env,
      E2E_URL: url,
      E2E_MODE: mode,
      E2E_COOKIE: ["__Host-downdeck_session", ...suffix.slice(1)].join("_"),
      E2E_KEY: control,
      E2E_READ_KEY: read,
    };
    const cli = join(import.meta.dirname, "node_modules", "@playwright", "test", "cli.js");
    const pw = spawn(
      process.execPath,
      [cli, "test", "--output", join(dir, "results"), ...(project ? ["--project", project] : [])],
      { stdio: ["ignore", "pipe", "pipe"], env, cwd: import.meta.dirname },
    );
    pw.stdout.on("data", (d) => (output += d));
    pw.stderr.on("data", (d) => (output += d));
    ok = (await new Promise((resolve) => pw.on("close", resolve))) === 0;
    if (proxy?.refused.length) {
      ok = false;
      output += `requests outside ${PREFIX}/: ${proxy.refused.join(", ")}\n`;
    }
    if (!ok) output += `--- daemon log ---\n${log.slice(-4000)}`;
  } catch (err) {
    output += `${err}\n`;
  } finally {
    proxy?.close();
    if (child) {
      const gone = new Promise((r) => child.on("close", r));
      child.kill();
      await gone;
    }
    try {
      rmSync(dir, { recursive: true, force: true });
    } catch {
      // best effort
    }
  }
  console.log(`\n===== ${mode}: ${ok ? "PASSED" : "FAILED"} =====\n${output}`);
  return ok;
}

const status = (url, ca) =>
  new Promise((resolve) => {
    get(url, { ca, agent: false }, (res) => {
      res.resume();
      resolve(res.statusCode);
    }).on("error", () => resolve(0));
  });

// The modes share nothing, so they run at the same time.
const results = await Promise.all(modes.map(runMode));
process.exit(results.every(Boolean) ? 0 : 1);
