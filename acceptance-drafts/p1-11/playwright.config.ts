/**
 * P1.11 — Playwright projects for the `kn/ui/` suite (spec §6, Q17). Draft; lands as the `kn/ui`
 * projects of kn-acceptance's config. Status: not yet run. Environment: see support.ts.
 *
 * - `kn-ui-setup` signs in through kn-identity's form once per run and saves the browser state
 *   (admin, and the member user when set).
 * - `kn-ui` runs every suite on the admin's saved state. Suites that must start signed out
 *   (login, logout, real sign-in, boot) set `storageState: SIGNED_OUT` themselves.
 *
 * One run must finish inside the access-token lifetime (1 h, spec 09a R18): every context
 * starts from the same saved session, and none may spend its refresh token (spec 09b rotation;
 * README "First-run notes"). (review 2026-11-01, finding 2) The refresh token is the HttpOnly
 * cookie (`__Secure-kn_rt`, or `kn_rt` on an http loopback issuer), which the saved state holds
 * like any cookie, so every context shares
 * it. `globalTimeout` keeps a run under that; the saved state includes tokens, so `.auth/` is
 * never committed.
 */
import { defineConfig, devices } from '@playwright/test';

const baseURL = (process.env.UI_BASE_URL ?? '').replace(/\/+$/, '');
const secureOrigins = process.env.UI_SECURE_ORIGINS === '1';

const chrome = {
  ...devices['Desktop Chrome'],
  // Playwright's headless shell ignores the secure-origin flag; full Chromium honours it.
  ...(secureOrigins
    ? { channel: 'chromium', launchOptions: { args: [`--unsafely-treat-insecure-origin-as-secure=${baseURL}`] } }
    : {}),
};

export default defineConfig({
  testDir: 'kn/ui',
  fullyParallel: true,
  forbidOnly: true,
  retries: 0,
  globalTimeout: 50 * 60_000,
  timeout: 60_000,
  expect: { timeout: 15_000 },
  reporter: [['list'], ['html', { open: 'never' }]],
  use: {
    baseURL,
    trace: 'retain-on-failure',
    screenshot: 'only-on-failure',
  },
  projects: [
    {
      name: 'kn-ui-setup',
      testMatch: /auth\.setup\.ts/,
      use: chrome,
    },
    {
      name: 'kn-ui',
      testMatch: /.*\.spec\.ts/,
      dependencies: ['kn-ui-setup'],
      use: { ...chrome, storageState: '.auth/kn-ui-admin.json' },
    },
  ],
});
