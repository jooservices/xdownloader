import { defineConfig } from "vitest/config";

export default defineConfig({
  test: {
    environment: "jsdom",
    include: ["*.test.{ts,tsx}"],
    coverage: {
      provider: "v8",
      include: ["*.ts", "*.tsx", "../views/detail/Detail.tsx"],
      exclude: ["*.test.*", "*.config.*"],
      reporter: ["text"],
      thresholds: { lines: 100, branches: 100, functions: 100, statements: 100 },
    },
  },
});
