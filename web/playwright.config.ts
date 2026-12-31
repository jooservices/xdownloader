import { defineConfig } from "@playwright/test";

const PORT = 4173;

export default defineConfig({
  // Owner rule: no time limit on a test (the engine test builds the engine with cargo inside it).
  timeout: 0,
  outputDir: "app-web/node_modules/.playwright",
  testDir: "app-web/e2e",
  testMatch: "*.e2e.test.ts",
  testIgnore: "sample-mode.e2e.test.ts",
  use: { baseURL: `http://127.0.0.1:${String(PORT)}` },
  webServer: {
    command: `npm run build -w @xdownloader/app-web && npm run preview -w @xdownloader/app-web -- --host 127.0.0.1 --port ${String(PORT)} --strictPort`,
    url: `http://127.0.0.1:${String(PORT)}`,
    reuseExistingServer: false,
    cwd: "..",
  },
});
