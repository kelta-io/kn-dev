import { defineConfig, devices } from '@playwright/test';

export default defineConfig({
  testDir: './tests',
  // One stack, used by every case in order.
  workers: 1,
  forbidOnly: !!process.env.CI,
  retries: 0,
  // The first case pulls the images on a machine that has none.
  timeout: 10 * 60_000,
  expect: { timeout: 20_000 },
  reporter: [['list']],
  use: { ...devices['Desktop Chrome'], trace: 'off', screenshot: 'only-on-failure' },
});
