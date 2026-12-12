// The acceptance/org-tree/ suite: black-box specs for Kelta Next's org tree (Phase 9, kn-dev
// specs/p9/). Kelta Next only. HTTP only (API_BASE_URL); see README.md.
// One worker: the specs share tenant A's tree, and the quota cases change tenant A's limits and
// put them back.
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
