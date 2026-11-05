// The acceptance/api/ suite: black-box specs for Kelta Next's tenants, users and /api/me (slice p1/06), and
// collections and fields (slice p1/07). Kelta Next only. HTTP only (API_BASE_URL); see README.md.
// One worker: the specs share tenant A, and two cases need the stack's platform-admin grants to
// stay as they found them.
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
  projects: [
    { name: "api", testIgnore: /users\.spec\.ts$/ },
    // users.spec.ts deactivates the stack's one tenant A member, which revokes every token the
    // gate minted for it (spec R17): no case that holds MEMBER_TOKEN may run after it. Playwright
    // does not order files, so the file is a project of its own, listed last: with one worker the
    // projects run in the order they are listed. (`dependencies` would run the first project in
    // full, ignoring the gate's --grep-invert.)
    { name: "api-after-all", testMatch: /users\.spec\.ts$/ },
  ],
});
