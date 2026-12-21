// Prints one SHA-256 over every file of dist/ (sorted relative paths + contents). Two clean builds
// of the same tree must print the same value (byte-reproducible build gate).
import { createHash } from "node:crypto";
import { readdirSync, readFileSync, statSync } from "node:fs";
import { join, relative } from "node:path";
import { fileURLToPath } from "node:url";

const walk = (dir) =>
  readdirSync(dir).flatMap((name) => {
    const p = join(dir, name);
    return statSync(p).isDirectory() ? walk(p) : [p];
  });

export function hashDist(root) {
  const h = createHash("sha256");
  for (const p of walk(root).sort()) {
    h.update(relative(root, p).replace(/\\/g, "/"));
    h.update("\0");
    h.update(readFileSync(p));
    h.update("\0");
  }
  return h.digest("hex");
}

if (process.argv[1] && fileURLToPath(import.meta.url) === process.argv[1]) {
  console.log(hashDist(fileURLToPath(new URL("../dist/", import.meta.url))));
}
