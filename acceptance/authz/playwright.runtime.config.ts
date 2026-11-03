import { defineConfig } from "@playwright/test";
import base from "./playwright.config";

// A separate entry keeps ordinary authorization runs independent of operator fault controls.
export default defineConfig({
  ...base,
  testIgnore: [],
  testMatch: "**/runtime-faults.spec.ts",
  retries: 0,
});
