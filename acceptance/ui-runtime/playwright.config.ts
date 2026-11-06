import { defineConfig, devices } from '@playwright/test';
export default defineConfig({
  testDir: './tests', fullyParallel: true, forbidOnly: !!process.env.CI, retries: 0,
  timeout: 90_000, globalTimeout: 30 * 60_000, expect: { timeout: 5000 },
  reporter: [['list']],
  use: {
    ...devices['Desktop Chrome'], baseURL: process.env.UI_BASE_URL,
    trace: 'off', screenshot: 'off',
    ...(process.env.UI_SECURE_ORIGINS === '1' ? { channel: 'chromium', launchOptions: {
      args: [`--unsafely-treat-insecure-origin-as-secure=${process.env.UI_BASE_URL}`],
    } } : {}),
  },
});
