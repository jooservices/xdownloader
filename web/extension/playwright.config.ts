import { defineConfig } from "@playwright/test";

export default defineConfig({
  testDir: "./e2e",
  testMatch: "*.e2e.test.ts",
  outputDir: "dist/test-results",
  workers: 1,
  reporter: "list",
});
