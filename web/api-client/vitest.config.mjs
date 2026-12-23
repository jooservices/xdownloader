import { defineConfig } from "vitest/config";

export default defineConfig({
  test: {
    testTimeout: 180000,
    coverage: {
      provider: "v8",
      include: ["index.ts", "generate.mjs", "generate-lib.mjs"],
      reporter: ["text"],
      thresholds: {
        lines: 100,
        branches: 100,
        functions: 100,
        statements: 100,
      },
    },
  },
});
