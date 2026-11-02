// The kn/api/ suite: black-box specs for Kelta Next's tenants, users and /api/me (slice p1/06), and
// collections and fields (slice p1/07). Kelta Next only: no case is `@contract`, so nothing here
// runs on today's Kelta (the contract cases of `/api/me` and of user-collection records are in
// ../../api/). HTTP only (API_BASE_URL); see README.md. One worker: the specs share tenant A, and
// two cases need the stack's platform-admin grants to stay as they found them.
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
