import { vitePreprocess } from "@sveltejs/vite-plugin-svelte";

export default {
  preprocess: vitePreprocess(),
  // Without the word "svelte-" in each class: there are more than a thousand.
  // `tree` makes smaller code than `html`. It costs time only for the first copy of a template.
  compilerOptions: {
    runes: true,
    fragments: "tree",
    cssHash: ({ hash, css }) => `s${hash(css)}`,
  },
};
