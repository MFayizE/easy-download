// Reads the pixels of a PNG with 8 bits per channel, without interlacing: what our icons are.
import { inflateSync } from "node:zlib";

export function readPng(file) {
  if (file.length < 33 || file.readUInt32BE(0) !== 0x89504e47) throw new Error("not a PNG");
  const [width, height] = [file.readUInt32BE(16), file.readUInt32BE(20)];
  const [depth, colour, interlace] = [file[24], file[25], file[28]];
  const channels = { 0: 1, 2: 3, 4: 2, 6: 4 }[colour];
  if (depth !== 8 || !channels || interlace !== 0) throw new Error("unsupported kind of PNG");

  const parts = [];
  for (let at = 8; at < file.length; at += file.readUInt32BE(at) + 12) {
    if (file.toString("latin1", at + 4, at + 8) === "IDAT") {
      parts.push(file.subarray(at + 8, at + 8 + file.readUInt32BE(at)));
    }
  }
  const raw = inflateSync(Buffer.concat(parts));
  const line = width * channels;
  const out = Buffer.alloc(line * height);
  for (let y = 0; y < height; y += 1) {
    const filter = raw[y * (line + 1)];
    for (let x = 0; x < line; x += 1) {
      const i = y * line + x;
      const left = x >= channels ? out[i - channels] : 0;
      const up = y > 0 ? out[i - line] : 0;
      const corner = x >= channels && y > 0 ? out[i - line - channels] : 0;
      const p = left + up - corner;
      const [a, b, c] = [Math.abs(p - left), Math.abs(p - up), Math.abs(p - corner)];
      const paeth = a <= b && a <= c ? left : b <= c ? up : corner;
      const guess = [0, left, up, (left + up) >> 1, paeth][filter];
      out[i] = raw[y * (line + 1) + 1 + x] + guess;
    }
  }
  /** Red, green, blue and alpha of a pixel. */
  const pixel = (x, y) => {
    const v = out.subarray((y * width + x) * channels, (y * width + x + 1) * channels);
    const alpha = channels % 2 === 0 ? v[channels - 1] : 255;
    return channels < 3 ? [v[0], v[0], v[0], alpha] : [v[0], v[1], v[2], alpha];
  };
  return { width, height, pixel };
}
