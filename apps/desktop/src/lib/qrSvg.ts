/**
 * QR codes (ISO/IEC 18004) for short texts such as the address of a computer, made without any
 * request: byte mode, error correction level L, versions 1 to 4 (up to 78 bytes), mask 0.
 */

export interface QrMatrix {
  size: number;
  /** Rows of modules; `true` is dark. */
  modules: boolean[][];
}

/** One block of code words each. `align`: the centre of the alignment pattern. */
const VERSIONS = [
  { size: 21, dataWords: 19, checkWords: 7, align: 0 },
  { size: 25, dataWords: 34, checkWords: 10, align: 18 },
  { size: 29, dataWords: 55, checkWords: 15, align: 22 },
  { size: 33, dataWords: 80, checkWords: 20, align: 26 },
] as const;

/** Product in GF(256) with the polynomial x^8 + x^4 + x^3 + x^2 + 1. */
function multiply(a: number, b: number): number {
  let product = 0;
  for (let bit = 7; bit >= 0; bit -= 1) {
    product = (product << 1) ^ ((product >> 7) * 0x11d);
    product ^= ((b >> bit) & 1) * a;
  }
  return product;
}

/** The check words of Reed and Solomon. */
function checkWords(data: readonly number[], count: number): number[] {
  // The generator polynomial without its first coefficient, which is 1.
  let generator = [...new Array<number>(count - 1).fill(0), 1];
  let root = 1;
  for (let i = 0; i < count; i += 1) {
    generator = generator.map((g, j) => multiply(g, root) ^ (generator[j + 1] ?? 0));
    root = multiply(root, 2);
  }
  let rest = new Array<number>(count).fill(0);
  for (const word of data) {
    const factor = word ^ (rest[0] ?? 0);
    rest = generator.map((g, j) => (rest[j + 1] ?? 0) ^ multiply(g, factor));
  }
  return rest;
}

/** Mode, length, text, end and padding. */
function dataWords(text: Uint8Array, count: number): number[] {
  const bits = ["0100", text.length.toString(2).padStart(8, "0")];
  for (const byte of text) bits.push(byte.toString(2).padStart(8, "0"));
  bits.push("0000");
  const words = (bits.join("").match(/.{8}/g) ?? []).map((byte) => parseInt(byte, 2));
  for (let pad = 0; words.length < count; pad += 1) words.push(pad % 2 === 0 ? 0xec : 0x11);
  return words;
}

/** Level L and mask 0 with their own error correction. The same 15 bits for every code here. */
const FORMAT = 0b111011111000100;

export function encodeQrMatrix(text: string): QrMatrix | null {
  const bytes = new TextEncoder().encode(text.trim());
  const version = VERSIONS.find((v) => bytes.length <= v.dataWords - 2);
  if (bytes.length === 0 || !version) return null;
  const { size, align } = version;
  const data = dataWords(bytes, version.dataWords);
  const words = [...data, ...checkWords(data, version.checkWords)];

  // -1: not decided yet.
  const cells = new Int8Array(size * size).fill(-1);
  const put = (row: number, col: number, dark: boolean) => {
    if (row >= 0 && col >= 0 && row < size && col < size) cells[row * size + col] = dark ? 1 : 0;
  };
  const isFree = (row: number, col: number) => cells[row * size + col] === -1;
  /** Square rings around a centre; those at the distances in `light` are light. */
  const rings = (row: number, col: number, radius: number, light: readonly number[]) => {
    for (let r = -radius; r <= radius; r += 1) {
      for (let c = -radius; c <= radius; c += 1) {
        put(row + r, col + c, !light.includes(Math.max(Math.abs(r), Math.abs(c))));
      }
    }
  };

  for (let i = 0; i < size; i += 1) {
    put(6, i, i % 2 === 0);
    put(i, 6, i % 2 === 0);
  }
  rings(3, 3, 4, [2, 4]);
  rings(3, size - 4, 4, [2, 4]);
  rings(size - 4, 3, 4, [2, 4]);
  if (align > 0) rings(align, align, 2, [1]);

  // The format stands twice: around the first corner, and shared between the two others.
  for (let i = 0; i < 15; i += 1) {
    const dark = ((FORMAT >> i) & 1) === 1;
    put(i < 6 ? i : i < 8 ? i + 1 : 8, i < 8 ? 8 : i === 8 ? 7 : 14 - i, dark);
    if (i < 8) put(8, size - 1 - i, dark);
    else put(size - 15 + i, 8, dark);
  }
  put(size - 8, 8, true);

  // The bits run up and down in columns of two, from the right, around everything above.
  let next = 0;
  for (let right = size - 1; right > 0; right -= 2) {
    if (right === 6) right = 5;
    const upwards = ((right + 1) & 2) === 0;
    for (let i = 0; i < size; i += 1) {
      const row = upwards ? size - 1 - i : i;
      for (const col of [right, right - 1]) {
        if (!isFree(row, col)) continue;
        const bit = ((words[next >> 3] ?? 0) >> (7 - (next & 7))) & 1;
        next += 1;
        put(row, col, (bit === 1) !== ((row + col) % 2 === 0));
      }
    }
  }

  const modules = Array.from({ length: size }, (_, row) =>
    Array.from({ length: size }, (_, col) => cells[row * size + col] === 1),
  );
  return { size, modules };
}
