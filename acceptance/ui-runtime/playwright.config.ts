import { defineConfig, devices } from '@playwright/test';
export default defineConfig({
  testDir: './tests',
  // One worker, as acceptance/ui: the cases write views, routes, grants and profiles in one tenant,
  // and each write rebuilds that tenant's authorization snapshot. Parallel workers keep it
  // rebuilding, so the cases meet `503 DATABASE_BUSY` and the tenant's concurrency limit instead of
  // the behaviour they test.
  workers: 1, forbidOnly: !!process.env.CI, retries: 0,
  timeout: 90_000, globalTimeout: 50 * 60_000, expect: { timeout: 5000 },
  reporter: [['list']],
  use: {
    ...devices['Desktop Chrome'], baseURL: process.env.UI_BASE_URL,
    trace: 'off', screenshot: 'off',
    ...(process.env.UI_SECURE_ORIGINS === '1' ? { channel: 'chromium', launchOptions: {
      args: [`--unsafely-treat-insecure-origin-as-secure=${process.env.UI_BASE_URL}`],
    } } : {}),
  },
});
