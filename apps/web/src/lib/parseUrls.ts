/** One URL per non-empty line; surrounding whitespace is dropped. */
export function parseUrls(raw: string): string[] {
  return raw
    .split(/\r?\n/)
    .map((l) => l.trim())
    .filter((l) => l.length > 0);
}
