// Starts a real remote+web-ui daemon (HTTPS, ephemeral cert, control + read keys), runs the
// Playwright suite against it, and always tears the daemon down.
//   node run.mjs --daemon <ezdl-daemon> --ezdl <ezdl> [--project chromium|firefox]
import { spawn, spawnSync } from "node:child_process";
import { mkdtempSync, mkdirSync, readFileSync, rmSync } from "node:fs";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";

const args = process.argv.slice(2);
const opt = (name) => {
  const i = args.indexOf(name);
  return i >= 0 ? args[i + 1] : undefined;
};
const daemon = opt("--daemon");
const ezdl = opt("--ezdl");
const project = opt("--project");
if (!daemon || !ezdl) {
  console.error("usage: node run.mjs --daemon <ezdl-daemon> --ezdl <ezdl> [--project chromium|firefox]");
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

const dir = mkdtempSync(join(tmpdir(), "ezdl-e2e-"));
let child = null;
let code = 1;
try {
  const cert = join(dir, "cert.pem");
  const key = join(dir, "key.pem");
  run(ezdl, ["remote", "cert", "generate", "--out-cert", cert, "--out-key", key]);
  const portable = join(dir, "portable");
  mkdirSync(join(dir, "dest-root"), { recursive: true });
  const control = run(daemon, ["--portable", portable, "remote-key", "create", "--label", "e2e-control", "--scope", "control"]);
  const read = run(daemon, ["--portable", portable, "remote-key", "create", "--label", "e2e-read", "--scope", "read"]);
  const port = await freePort();
  const url = `https://localhost:${port}`;
  child = spawn(
    daemon,
    [
      "--portable", portable,
      "--listen-remote", `127.0.0.1:${port}`,
      "--tls-cert", cert,
      "--tls-key", key,
      "--public-origin", url,
      "--remote-dest-root", join(dir, "dest-root"),
    ],
    { stdio: ["ignore", "pipe", "pipe"] },
  );
  let log = "";
  child.stdout.on("data", (d) => (log += d));
  child.stderr.on("data", (d) => (log += d));

  // Wait for readiness (TLS up and the shell served).
  const deadline = Date.now() + 60_000;
  process.env.NODE_TLS_REJECT_UNAUTHORIZED = "0"; // readiness probe only, ephemeral local cert
  for (;;) {
    try {
      const res = await fetch(`${url}/`);
      if (res.status === 200) break;
    } catch {
      // not up yet
    }
    if (Date.now() > deadline) throw new Error(`daemon never became ready:\n${log}`);
    await new Promise((r) => setTimeout(r, 200));
  }
  delete process.env.NODE_TLS_REJECT_UNAUTHORIZED;

  const env = { ...process.env, E2E_URL: url, E2E_KEY: control, E2E_READ_KEY: read };
  const pw = spawnSync(
    process.platform === "win32" ? "npx.cmd" : "npx",
    ["playwright", "test", ...(project ? ["--project", project] : [])],
    { stdio: "inherit", env, shell: process.platform === "win32" },
  );
  code = pw.status ?? 1;
  if (code !== 0) console.error(`--- daemon log ---\n${log.slice(-4000)}`);
} catch (err) {
  console.error(String(err));
} finally {
  if (child) child.kill();
  try {
    rmSync(dir, { recursive: true, force: true });
  } catch {
    // best effort
  }
}
process.exit(code);
