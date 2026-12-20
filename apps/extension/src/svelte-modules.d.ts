// Ambient module for `import App from "./App.svelte"` (svelte-check resolves the real component
// types for .svelte files; this covers imports from plain .ts entrypoints).
declare module "*.svelte" {
  import type { Component } from "svelte";
  const component: Component;
  export default component;
}
