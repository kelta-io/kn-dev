// The acceptance/app-profile/ suite: the reference client of the customer app profile (kn-dev
// spec p10/15 R32). Kelta Next only. HTTP only (API_BASE_URL); see README.md.
// One worker: the cases share one registered app and change its budget and its realtime switch.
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
