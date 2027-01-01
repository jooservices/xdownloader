import { defineConfig } from "vitest/config";

export default defineConfig({
  test: {
    environment: "jsdom",
    setupFiles: ["./test-setup.ts"],
    include: ["*.test.{ts,tsx}"],
    testTimeout: 30000,
    coverage: {
      provider: "v8",
      allowExternal: true,
      include: ["*.ts", "*.tsx", "../views/access/*.ts", "../views/access/*.tsx", "../views/add/*.ts", "../views/add/*.tsx", "../views/downloads/*.ts", "../views/downloads/*.tsx", "../views/settings/*.ts", "../views/settings/*.tsx", "../views/detail/Detail.tsx", "../views/detail/Log.tsx", "../views/detail/Properties.tsx", "../views/detail/PropertiesFields.tsx", "../views/detail/properties-model.ts", "../views/detail/Preview.tsx", "../views/detail/preview-model.ts", "../views/plan/*.ts", "../views/plan/*.tsx", "../views/source/*.ts", "../views/source/*.tsx"],
      exclude: ["*.test.*", "*.config.*"],
      reporter: ["text"],
      thresholds: { lines: 100, branches: 100, functions: 100, statements: 100 },
    },
  },
});
