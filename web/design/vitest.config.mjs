import { defineConfig } from "vitest/config";

export default defineConfig({
  test: {
    testTimeout: 180000,
    coverage: {
      provider: "v8",
      include: [
        "theme.ts",
        "i18n/index.ts",
        "i18n/check.ts",
        "errors/catalogue.ts",
        "errors/codes.ts",
        "kit.tsx",
        "Message.tsx",
        "IconAction.tsx",
      ],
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
