import { defineConfig } from "vitest/config";

export default defineConfig({
  test: {
    exclude: ["e2e/**", "node_modules/**"],
    coverage: {
      provider: "v8",
      include: ["bridge/port.ts", "capture/handoff.ts", "capture/key.ts", "capture/offer.ts", "entrypoints/popup/count.ts", "media/detect.ts", "media/index.ts", "browsers/index.ts", "permissions/options.ts"],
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
