// The kn/platform/ suite: black-box specs for Kelta Next's platform services. Kelta Next only:
// no case is `@contract`, so nothing here runs on today's Kelta. The event specs write over HTTP
// (API_BASE_URL) and read NATS JetStream (NATS_URL); see README.md. One worker: the specs share
// tenant A, and the config cases read every config event of that tenant.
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
