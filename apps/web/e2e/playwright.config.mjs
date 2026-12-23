import { defineConfig } from "@playwright/test";

// The page under test is served by a real `downdeck-daemon --features remote,web-ui` over HTTPS with an
// ephemeral self-signed certificate: `ignoreHTTPSErrors` applies to THIS test browser context only.
export default defineConfig({
  testDir: ".",
  testMatch: /.*\.spec\.mjs/,
  timeout: 60_000,
  expect: { timeout: 15_000 },
  fullyParallel: false,
  workers: 1,
  retries: 0,
  reporter: [["list"]],
  use: {
    baseURL: process.env.E2E_URL,
    ignoreHTTPSErrors: true,
    trace: "off",
  },
  projects: [
    { name: "chromium", use: { browserName: "chromium" } },
    { name: "firefox", use: { browserName: "firefox" } },
  ],
});
