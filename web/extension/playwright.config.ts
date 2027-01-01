import { defineConfig } from "@playwright/test";

export default defineConfig({
  globalSetup: "./e2e/warm-up.ts",
  testDir: "./e2e",
  testMatch: "*.e2e.test.ts",
  outputDir: "dist/test-results",
  workers: 1,
  reporter: "list",
});
