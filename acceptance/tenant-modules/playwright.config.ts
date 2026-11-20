// The acceptance/tenant-modules/ suite: black-box specs for Kelta Next's Phase 6 tenant modules
// (spec p6/README.md), one folder per module (kn-alerting/). Kelta Next only; see README.md for the
// environment. One worker: the module fixture (acceptance/modules/support/module-fixture.mjs)
// listens on one fixed port that the stack fetches from, and the specs share tenant A's install.
// The browser cases' UI_SECURE_ORIGINS works as in acceptance/ui-runtime.
import { defineConfig } from "@playwright/test";

export default defineConfig({
  testDir: ".",
  testMatch: "*/*.spec.ts",
  fullyParallel: false,
  workers: 1,
  retries: process.env.CI ? 1 : 0,
  forbidOnly: !!process.env.CI,
  timeout: 300_000,
  expect: { timeout: 15_000 },
  reporter: process.env.CI ? [["list"], ["html", { open: "never" }], ["junit"]] : [["list"]],
  use: {
    trace: "retain-on-failure",
    ...(process.env.UI_SECURE_ORIGINS === "1"
      ? {
          channel: "chromium",
          launchOptions: { args: [`--unsafely-treat-insecure-origin-as-secure=${process.env.UI_BASE_URL}`] },
        }
      : {}),
  },
});
