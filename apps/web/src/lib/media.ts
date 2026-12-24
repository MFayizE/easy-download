import { MediaQuery } from "svelte/reactivity";

/** Test environments have no `matchMedia`; there the wide layout is used. */
const query = (q: string): { readonly current: boolean } =>
  typeof window.matchMedia === "function" ? new MediaQuery(q) : { current: false };

/** Phones and small tablets in portrait. The style sheets use the same width. */
export const narrow = query("(max-width: 719px)");
export const systemDark = query("(prefers-color-scheme: dark)");
