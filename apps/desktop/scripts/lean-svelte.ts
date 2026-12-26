import type { Plugin } from "vite";

interface Part {
  file: string;
  /** Must be there, or Svelte has changed. */
  has: string[];
  lean: (code: string) => string;
}

const HYDRATING = "export let hydrating = false;";
const ASSIGNED = "\thydrating = value;\n";

const PARTS: Part[] = [
  {
    file: "/svelte/src/internal/client/dom/hydration.js",
    has: [HYDRATING, ASSIGNED],
    lean: (code) => code.replace(HYDRATING, HYDRATING.replace("let", "const")).replace(ASSIGNED, ""),
  },
  {
    file: "/svelte/src/internal/client/dom/elements/custom-element.js",
    has: ["export function create_custom_element("],
    lean: () => "export function create_custom_element() {}\n",
  },
];

/**
 * Leaves out the parts of Svelte that no window needs: custom elements, and taking over a page
 * that a server has drawn. Svelte wants both to disappear by themselves, but the bundler only
 * drops the second one when it is a constant. A new version of Svelte that looks different stops
 * the build here, and then this file has to be checked again.
 */
export function leanSvelte(): Plugin {
  const seen = new Set<Part>();
  return {
    name: "lean-svelte",
    apply: "build",
    enforce: "pre",
    transform: {
      filter: { id: /svelte[\\/]src[\\/]internal[\\/]client[\\/]dom[\\/]/ },
      handler(code, id) {
        const part = PARTS.find(({ file }) => id.replaceAll("\\", "/").endsWith(file));
        if (!part) return null;
        const text = code.replaceAll("\r\n", "\n");
        for (const wanted of part.has) {
          if (!text.includes(wanted)) this.error(`Svelte has changed: no “${wanted.trim()}” in ${id}`);
        }
        seen.add(part);
        return { code: part.lean(text), map: null };
      },
    },
    buildEnd(error) {
      if (!error && seen.size < PARTS.length) this.error("Svelte has changed: a part is missing.");
    },
  };
}
