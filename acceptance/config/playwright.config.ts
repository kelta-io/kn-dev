// The config/ suite (kn-dev specs p2/31, p2/36, p2/37): plan, apply, the round trip, bundles, the
// git workflow and managed by git. Kelta Next only. One worker: a whole-tenant plan compares every
// config item, so no other case may write config while one runs.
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
  use: { trace: "retain-on-failure" },
});
