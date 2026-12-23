/// <reference types="vitest/config" />
import { defineConfig } from "vite";
import { svelte } from "@sveltejs/vite-plugin-svelte";
import { svelteTesting } from "@testing-library/svelte/vite";

// The dev server is loopback-only (a network-exposed Vite dev server is an RCE vector).
// `/v1` is proxied to a locally running `downdeck-daemon --listen-remote` for development.
export default defineConfig({
  // Relative URLs: the same files work at `/` and below any path that a proxy or `--base-path` adds.
  base: "./",
  plugins: [svelte(), svelteTesting()],
  clearScreen: false,
  server: {
    host: "127.0.0.1",
    port: 1430,
    strictPort: true,
    proxy: {
      "/v1": { target: "https://127.0.0.1:8443", secure: false, ws: true },
    },
  },
  build: {
    target: "es2022",
    outDir: "dist",
    emptyOutDir: true,
    sourcemap: false,
    // The CSP forbids inline scripts: no inline modulepreload polyfill, no inlined assets.
    modulePreload: { polyfill: false },
    assetsInlineLimit: 0,
    cssCodeSplit: false,
    rollupOptions: { output: { entryFileNames: "assets/[name]-[hash].js", assetFileNames: "assets/[name]-[hash][extname]" } },
  },
  test: {
    environment: "jsdom",
    include: ["src/**/*.test.ts", "scripts/**/*.test.mjs"],
  },
});
