// The acceptance/modules/ suite: black-box specs for Kelta Next's Phase 4 module host (spec
// p4/README.md). Kelta Next only; see README.md for the environment. One worker: the module
// fixture (support/module-fixture.mjs) listens on one fixed port that the stack fetches from, and
// the specs share tenant A and the platform registry.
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
  },
});
