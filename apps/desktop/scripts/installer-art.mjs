// Draws the pictures of the installers from the symbol, the colours and the font of the application.
//
//   node scripts/installer-art.mjs
//
// The results are committed, because a release build has no browser. Run it again after a change of
// the brand. Playwright comes from `apps/web/e2e`, like in `e2e/smoke.mjs`.
import { readFileSync, writeFileSync } from "node:fs";
import { createRequire } from "node:module";
import { fileURLToPath } from "node:url";

const at = (path) => fileURLToPath(new URL(path, import.meta.url));
const { chromium } = createRequire(at("../../web/e2e/package.json"))("@playwright/test");

const mark = readFileSync(at("../src/lib/brand/BrandMark.svelte"), "utf8");
const symbol = mark.match(/<g class="symbol">([\s\S]*?)<\/g>/)[1];
const word = mark.match(/class="word"\s+(transform="[^"]+"\s+d="[^"]+")/)[1];
const font = readFileSync(at("../src/assets/fonts/Manrope-Variable.woff2")).toString("base64");
const tokens = readFileSync(at("../src/styles/tokens.css"), "utf8");
/** The first value of a token is the one of the light theme. */
const color = (name) => tokens.match(new RegExp(`--${name}: (#[0-9a-f]{6});`))[1];

const svgSymbol = (x, y, size, fill) =>
  `<svg x="${x}" y="${y}" width="${size}" height="${size}" viewBox="0 0 120 120" fill="${fill}">${symbol}</svg>`;
const svgLogo = (x, y, height, fill, text) =>
  `<svg x="${x}" y="${y}" width="${(height * 527) / 109}" height="${height}" viewBox="8 6 527 109">
    <g fill="${fill}">${symbol}</g><path fill="${text}" ${word}/></svg>`;
const ink = color("deck-bg");
/** The ink panel with the mark, and the outline of a stack at its bottom. */
const panel = (w, h) => {
  const size = w * 0.44;
  const name = w * 0.64;
  return `<svg width="${w}" height="${h}"><rect width="${w}" height="${h}" fill="${ink}"/>
    <g fill="none" stroke="${color("deck-line")}" stroke-width="1.6">
      ${[0, 1, 2]
        .map((i) => {
          const [y, half, drop] = [h * 0.79 + i * w * 0.13, w * 0.62, w * 0.3];
          return `<path d="M${w / 2 - half} ${y}L${w / 2} ${y + drop}L${w / 2 + half} ${y}"/>`;
        })
        .join("")}
    </g>
    ${svgSymbol((w - size) / 2, h * 0.24, size, color("deck-accent"))}
    <svg x="${(w - name) / 2}" y="${h * 0.24 + size * 1.16}" width="${name}" height="${(name * 60) / 391}" viewBox="143 24 391 60">
      <path fill="${color("deck-text")}" ${word}/></svg></svg>`;
};

const cobalt = color("accent");
const PICTURES = [
  // NSIS fits both to its controls, which grow with the scale of the display.
  { file: "windows/installer-header.bmp", w: 300, h: 114, draw: (w, h) => `<rect width="${w}" height="${h}" fill="#fff"/>${svgSymbol(w - 92, (h - 68) / 2, 68, cobalt)}` },
  { file: "windows/installer-sidebar.bmp", w: 328, h: 628, draw: panel },
  // WiX writes its texts on the white parts.
  { file: "windows/msi-banner.bmp", w: 493, h: 58, bits: 8, draw: (w, h) => `<rect width="${w}" height="${h}" fill="#fff"/>${svgSymbol(w - 50, 11, 36, cobalt)}` },
  { file: "windows/msi-dialog.bmp", w: 493, h: 312, bits: 8, draw: (w, h) => `<rect width="${w}" height="${h}" fill="#fff"/>${panel(164, h)}` },
  // The icons of the application and of the folder stand at (170, 220) and (490, 220).
  {
    file: "macos/dmg-background.png",
    w: 660,
    h: 400,
    draw: (w, h) => `<rect width="${w}" height="${h}" fill="${color("bg-app")}"/>
      ${svgLogo((w - 193) / 2, 44, 40, cobalt, color("text-primary"))}
      <text x="${w / 2}" y="122" text-anchor="middle" font-family="Manrope" font-size="15" font-weight="500" fill="${color("text-secondary")}">Drag Downdeck to the Applications folder</text>
      <path d="M284 220H372M352 200L374 220 352 240" fill="none" stroke="${cobalt}" stroke-width="5" stroke-linecap="round" stroke-linejoin="round"/>`,
  },
];

/** A picture without compression: 24 bits, or 8 with a palette of the colours that occur most. */
function bitmap(w, h, rgba, bits = 24) {
  const colorAt = (i) => (rgba[i] << 16) | (rgba[i + 1] << 8) | rgba[i + 2];
  let palette = [];
  if (bits === 8) {
    const uses = new Map();
    for (let i = 0; i < rgba.length; i += 4) uses.set(colorAt(i), (uses.get(colorAt(i)) ?? 0) + 1);
    palette = [...uses].sort((a, b) => b[1] - a[1]).slice(0, 256).map(([c]) => c);
  }
  const distance = (a, b) =>
    [16, 8, 0].reduce((sum, s) => sum + (((a >> s) & 255) - ((b >> s) & 255)) ** 2, 0);
  const nearest = new Map();
  const index = (c) => {
    if (!nearest.has(c)) {
      nearest.set(c, palette.reduce((best, p, i) => (distance(p, c) < distance(palette[best], c) ? i : best), 0));
    }
    return nearest.get(c);
  };
  const stride = Math.ceil((w * bits) / 32) * 4;
  const start = 54 + palette.length * 4;
  const out = Buffer.alloc(start + stride * h);
  out.write("BM");
  out.writeUInt32LE(out.length, 2);
  out.writeUInt32LE(start, 10);
  out.writeUInt32LE(40, 14);
  out.writeInt32LE(w, 18);
  out.writeInt32LE(h, 22);
  out.writeUInt16LE(1, 26);
  out.writeUInt16LE(bits, 28);
  out.writeUInt32LE(stride * h, 34);
  out.writeUInt32LE(palette.length, 46);
  palette.forEach((c, i) => out.writeUInt32LE(c, 54 + i * 4));
  for (let y = 0; y < h; y++) {
    for (let x = 0; x < w; x++) {
      const c = colorAt((y * w + x) * 4);
      const row = start + (h - 1 - y) * stride;
      if (bits === 8) out[row + x] = index(c);
      else out.writeUIntLE(c, row + x * 3, 3);
    }
  }
  return out;
}

const browser = await chromium.launch();
const page = await browser.newPage();
for (const { file, w, h, bits, draw } of PICTURES) {
  await page.setViewportSize({ width: w, height: h });
  await page.setContent(`<style>@font-face{font-family:Manrope;src:url(data:font/woff2;base64,${font});font-weight:400 800}
    body{margin:0}svg{display:block}</style><svg width="${w}" height="${h}">${draw(w, h)}</svg>`);
  await page.evaluate(() => document.fonts.ready);
  const png = await page.screenshot();
  let bytes = png;
  if (file.endsWith(".bmp")) {
    const pixels = await page.evaluate(async (data) => {
      const picture = await createImageBitmap(await (await fetch(`data:image/png;base64,${data}`)).blob());
      const canvas = new OffscreenCanvas(picture.width, picture.height).getContext("2d");
      canvas.drawImage(picture, 0, 0);
      return Array.from(canvas.getImageData(0, 0, picture.width, picture.height).data);
    }, png.toString("base64"));
    bytes = bitmap(w, h, pixels, bits);
  }
  writeFileSync(at(`../src-tauri/${file}`), bytes);
  console.log(`${file} ${w}x${h} ${bytes.length} B`);
}
await browser.close();
