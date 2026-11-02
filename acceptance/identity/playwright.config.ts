// The kn/identity/ suite: black-box specs for Kelta Next's OIDC provider, its sign-in form,
// direct login and claim links (slice p1/09a), and refresh, revocation, end-session and password
// change (slice p1/09b). Kelta Next only: no case is `@contract`, so nothing here runs on today's
// Kelta (the provider's contract cases are in ../../api/). HTTP through the edge (slice 10, in
// kn-dev's `kn serve`), plus Playwright's Chromium for the "a real browser …" cases; see
// README.md. One worker: the cases share the OIDC_USERNAME account,
// whose failure count a parallel case could push to the lockout.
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
