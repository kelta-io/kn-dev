import { defineConfig } from '@playwright/test';

export default defineConfig({
  testDir: './tests',
  // Each file starts a stack of its own; one at a time.
  workers: 1,
  forbidOnly: !!process.env.CI,
  retries: 0,
  // A first run pulls the images.
  timeout: 10 * 60_000,
  expect: { timeout: 60_000 },
  reporter: [['list']],
});
