/// <reference types="vitest/config" />
import { defineConfig } from "vite";
import { svelte } from "@sveltejs/vite-plugin-svelte";
import { svelteTesting } from "@testing-library/svelte/vite";
import { leanSvelte } from "./scripts/lean-svelte.ts";

// The dev server is bound to loopback only. CVE-2026-140097 (Vite dev-server RCE) is only
// exploitable when the dev server is network-exposed; `strictPort` + `127.0.0.1` keep it local.
/**
 * The main window is a build of its own, and `--mode small-windows` adds the others to it. What they
 * have in common is then in both, but the main window loads a tenth less in this way.
 */
const SMALL_WINDOWS = "small-windows";

export default defineConfig(({ mode }) => ({
  plugins: [leanSvelte(), svelte(), svelteTesting()],
  clearScreen: false,
  server: {
    host: "127.0.0.1",
    port: 1420,
    strictPort: true,
  },
  build: {
    target: "es2022",
    outDir: "dist",
    emptyOutDir: mode !== SMALL_WINDOWS,
    sourcemap: false,
    // Every web view that Tauri supports preloads modules by itself.
    modulePreload: { polyfill: false },
    // The CSP blocks `data:` URLs, so no asset may be inlined.
    assetsInlineLimit: 0,
    rollupOptions: {
      optimization: { inlineConst: true },
      // One file for all that several windows need: many small ones compress worse.
      output: { codeSplitting: { groups: [{ name: "shared", minShareCount: 2 }] } },
      input:
        mode === SMALL_WINDOWS
          ? { "drop-basket": "drop-basket.html", save: "save.html", progress: "progress.html" }
          : { main: "index.html" },
    },
  },
  test: {
    environment: "jsdom",
    // `src/lib/styles.test.ts` reads the style sheets.
    css: { include: /\.css/ },
    include: ["src/**/*.test.ts", "scripts/**/*.test.mjs"],
  },
}));
