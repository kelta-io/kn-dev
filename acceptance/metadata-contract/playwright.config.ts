// The metadata-contract/ suite (kn-dev spec p2/08): every config type's schema, its items, the
// validator's agreement with the schema, the dependency graph and the reference guards. Kelta Next
// only: no case is `@contract`. HTTP only (API_BASE_URL); see README.md. One worker: the graph
// cases compare whole-tenant answers, so no other case may write config while they run.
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
