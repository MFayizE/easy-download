// The icons of all three apps: their corners, the crop of the Web icon and the tray icon.
import { readdirSync, readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { readPng } from "../../web/scripts/png.mjs";

const read = (path) => readFileSync(`../${path}`);
const ICONS = "desktop/src-tauri/icons";

/** The images in an `.ico` or `.icns` file that are PNGs. */
function frames(path) {
  const file = read(path);
  const at = [];
  for (let i = file.indexOf("\x89PNG", 0, "latin1"); i >= 0; i = file.indexOf("\x89PNG", i + 4, "latin1")) at.push(i);
  return at.map((start, i) => readPng(file.subarray(start, at[i + 1])));
}
const corners = ({ width, height, pixel }) =>
  [[0, 0], [width - 1, 0], [0, height - 1], [width - 1, height - 1]].map(([x, y]) => pixel(x, y)[3]);

describe("application icons", () => {
  const tiles = [
    ...readdirSync(`../${ICONS}`).filter((f) => f.endsWith(".png")).map((f) => `${ICONS}/${f}`),
    ...[16, 32, 48, 128].map((s) => `extension/public/icon-${s}.png`),
    ...[192, 512].map((s) => `web/public/icon-${s}.png`),
  ];
  it.each(tiles)("%s has transparent corners", (path) => expect(corners(readPng(read(path)))).toEqual([0, 0, 0, 0]));

  it.each([["icon.ico", 6], ["icon.icns", 7]])("every image in %s has transparent corners", (name, least) => {
    const images = frames(`${ICONS}/${name}`);
    expect(images.length).toBeGreaterThanOrEqual(least);
    for (const image of images) expect(corners(image), `${image.width} px`).toEqual([0, 0, 0, 0]);
  });
});

describe("the Web icon that the system crops", () => {
  const { width, height, pixel } = readPng(read("web/public/icon-512-maskable.png"));
  const all = Array.from({ length: width * height }, (_, i) => [i % width, Math.floor(i / width)]);

  it("is opaque to the edge", () => expect(all.every(([x, y]) => pixel(x, y)[3] === 255)).toBe(true));
  it("keeps the mark inside the circle that is never cropped", () => {
    const ground = pixel(0, 0);
    const outside = all.filter(([x, y]) => Math.hypot(x + 0.5 - width / 2, y + 0.5 - height / 2) > width * 0.4);
    const differs = ([x, y]) => pixel(x, y).some((v, i) => Math.abs(v - ground[i]) > 8);
    expect(outside.filter(differs)).toEqual([]);
  });
});

describe("tray icon", () => {
  const source = read("desktop/src-tauri/src/tray.rs").toString("utf8");
  const chosen = (cfg) => {
    const at = source.indexOf(`#[cfg(${cfg})]\nconst TRAY_ICON`);
    return /include_image!\("icons\/([^"]+)"\)/.exec(source.slice(at === -1 ? source.length : at))?.[1];
  };
  const opaque = (name) => {
    const { width, height, pixel } = readPng(read(`${ICONS}/${name}`));
    const pixels = Array.from({ length: width * height }, (_, i) => pixel(i % width, Math.floor(i / width)));
    return pixels.filter((p) => p[3] > 0);
  };

  it("is a black template image on macOS, which the system recolours", () => {
    const name = chosen('target_os = "macos"');
    expect(opaque(name).filter(([r, g, b]) => Math.max(r, g, b) > 40)).toEqual([]);
    expect(source).toMatch(/\.icon_templated\(TRAY_ICON\)/);
  });
  it("is the coloured tile with its own background elsewhere", () => {
    const name = chosen('not(target_os = "macos")');
    const share = opaque(name).filter(([r, , b]) => b - r > 60).length / 32 ** 2;
    expect(share).toBeGreaterThan(0.5);
  });
});
