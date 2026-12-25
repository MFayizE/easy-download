import { expandWildcardUrl } from "./wildcards";

/** The links of a text, one in each line, and why a line was left out. */
export function parseUrls(raw: string): { urls: string[]; problem: string | null } {
  const urls = new Set<string>();
  let problem: string | null = null;
  for (const line of raw.split(/\r?\n/).map((l) => l.trim())) {
    if (line === "") continue;
    if (!/^[a-z][a-z\d+.-]*:/i.test(line)) {
      problem ??= `“${line.slice(0, 60)}” is not a link. A link starts with “https:”.`;
      continue;
    }
    const expanded = expandWildcardUrl(line);
    problem ??= expanded.problem ?? null;
    for (const url of expanded.urls) urls.add(url);
  }
  return { urls: [...urls], problem };
}
