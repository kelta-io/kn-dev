// The acceptance/auth/ suite: black-box specs for Kelta Next's Phase 5 identity slices (p5/01–p5/11).
// Kelta Next only, through the edge; see README.md. One worker: cases change tenant A's identity
// settings (the password policy, sign-in methods) for their own length, so they never overlap.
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
  use: { trace: "off" },
});
