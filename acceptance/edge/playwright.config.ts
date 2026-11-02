// The kn/edge/ suite: black-box specs for Kelta Next's edge (slice p1/10): tenant resolution,
// access tokens, the route check, routing, the edge's own errors, response headers, CORS and
// limits. Kelta Next only: no case is `@contract`, so nothing here runs on today's Kelta (the
// edge's contract cases are in ../../api/tests/edge/). HTTP only (API_BASE_URL, plus raw Node
// requests for the paths the Playwright client would normalize); see README.md. One worker: the
// specs share tenant A, and the tenant cases create and suspend tenants on the same edge.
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
