// The acceptance/automation/ suite: black-box specs for Kelta Next's Phase 3 automation (scheduled
// jobs, flows, approvals). Kelta Next only; see README.md for the environment. One worker: the
// specs share tenant A and its job scheduler, and some cases wait for a scheduled run.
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
