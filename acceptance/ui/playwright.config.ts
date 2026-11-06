// The acceptance/ui/ suite: the shell, its sign-in, boot and pages, and the catalog's blocks in a real
// browser (slice p1/11, spec §6, Q17). Kelta Next only: UI routes, markup and test ids are not
// external contract. See README.md for the environment and how to run it.
//
// - `kn-ui-setup` signs in through kn-identity's form once per run and saves the browser state
//   (the admin, and the member user when set) under .auth/ (gitignored: it holds tokens and the
//   refresh cookie).
// - `kn-ui` runs every spec on the admin's saved state. Specs that must start signed out (login,
//   logout, real sign-in, boot) set `storageState: SIGNED_OUT` themselves.
//
// One run must finish inside the access-token lifetime (1 h, spec 09a R18): every context starts
// from the same saved session, and none may spend its refresh token (spec 09b rotation; README
// "First-run notes"). The refresh token is the HttpOnly cookie (`__Secure-kn_rt`, or `kn_rt` on
// an http loopback issuer), which the saved state holds like any cookie, so every context shares
// it. `globalTimeout` keeps a run under that.
import { defineConfig, devices } from "@playwright/test";

const baseURL = (process.env.UI_BASE_URL ?? "").replace(/\/+$/, "");
const secureOrigins = process.env.UI_SECURE_ORIGINS === "1";

const chrome = {
  ...devices["Desktop Chrome"],
  // Playwright's headless shell ignores the secure-origin flag; full Chromium honours it.
  ...(secureOrigins
    ? { channel: "chromium", launchOptions: { args: [`--unsafely-treat-insecure-origin-as-secure=${baseURL}`] } }
    : {}),
};

export default defineConfig({
  testDir: "./tests",
  // One worker: every case defines collections and grants in the same tenant, and each change
  // rebuilds that tenant's authorization snapshot. Parallel workers keep it rebuilding, and the
  // cases then spend their time waiting out `503`s instead of testing the UI.
  workers: 1,
  forbidOnly: !!process.env.CI,
  retries: 0,
  globalTimeout: 50 * 60_000,
  timeout: 60_000,
  expect: { timeout: 15_000 },
  reporter: process.env.CI ? [["list"], ["html", { open: "never" }], ["junit"]] : [["list"]],
  use: {
    baseURL,
    trace: "retain-on-failure",
    screenshot: "only-on-failure",
  },
  projects: [
    {
      name: "kn-ui-setup",
      testMatch: /auth\.setup\.ts/,
      use: chrome,
    },
    {
      name: "kn-ui",
      testMatch: /.*\.spec\.ts/,
      dependencies: ["kn-ui-setup"],
      use: { ...chrome, storageState: ".auth/kn-ui-admin.json" },
    },
  ],
});
