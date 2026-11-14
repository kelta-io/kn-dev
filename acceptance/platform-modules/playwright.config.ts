// The acceptance/platform-modules/ suite: black-box specs for Kelta Next's Phase 5 platform modules
// and the CLI (spec p5/README.md, slices 12–22). Kelta Next only; see README.md for the environment.
// One worker: the tenant relay cases (spec p5/12) change one tenant's relay settings in order, and
// the CLI cases (spec p5/19) listen on loopback ports for their sign-ins and share tenant A's admin.
// The SES feedback cases (spec p5/13) run the SNS fixture on one fixed port the stack fetches from.
// The browser cases sign in through the shell; UI_SECURE_ORIGINS works as in acceptance/ui-runtime.
import { defineConfig } from "@playwright/test";

export default defineConfig({
  testDir: "./tests",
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
