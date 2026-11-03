// The acceptance/authz/ suite: black-box specs for Kelta Next's authorization, from slice p2/04 (profiles,
// the permissions catalog, /api/me). Kelta Next only. HTTP only (API_BASE_URL); see README.md. One
// worker: the specs share tenant A, and several change grants that /api/me reports.
import { defineConfig } from "@playwright/test";

export default defineConfig({
  testDir: "./tests",
  // The destructive paired-replica fixture has its own explicit runtime configuration.
  testIgnore: "**/runtime-faults.spec.ts",
  fullyParallel: false,
  workers: 1,
  retries: process.env.CI ? 1 : 0,
  forbidOnly: !!process.env.CI,
  timeout: 300_000,
  expect: { timeout: 15_000 },
  reporter: process.env.CI ? [["list"], ["html", { open: "never" }], ["junit"]] : [["list"]],
  use: { trace: "retain-on-failure" },
});
