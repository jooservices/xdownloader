import { resolve } from "node:path";
import { defineConfig } from "@playwright/test";
import { appCommand } from "./tools/check-views/job.mjs";
import { freePort } from "./tools/check-views/runner.mjs";

const webRoot = import.meta.dirname;
const repositoryRoot = resolve(webRoot, "..");
const samplePortEnv = "XDWL_508_SAMPLE_E2E_PORT";
const port = Number(process.env[samplePortEnv] ?? (await freePort()));
process.env[samplePortEnv] = String(port);
const origin = `http://127.0.0.1:${String(port)}`;

export default defineConfig({
  testDir: resolve(webRoot, "app-web/e2e"),
  testMatch: "sample-mode.e2e.test.ts",
  outputDir: resolve(webRoot, "app-web/node_modules/.playwright-sample"),
  workers: 1,
  reporter: "list",
  use: { baseURL: origin },
  webServer: {
    command: appCommand(port),
    cwd: repositoryRoot,
    url: origin,
    reuseExistingServer: false,
  },
});
