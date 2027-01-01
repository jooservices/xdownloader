import { defineConfig } from "vitest/config";

export default defineConfig({
  test: {
    environment: "jsdom",
    setupFiles: ["./test-setup.ts"],
    include: ["*.test.{ts,tsx}"],
    coverage: {
      provider: "v8",
      include: ["actions.ts", "verify.ts", "operations.ts", "frame.ts", "preferences.ts", "engine-settings.ts", "capture-policy.ts", "add.ts", "batch-add.ts", "batch.ts", "feed.ts", "lists.ts", "events.ts", "events.worker.ts", "store.ts", "hooks.ts", "downloads.ts", "modules.ts", "log.ts", "files.ts", "pattern.ts", "if-match.ts", "queues.ts", "categories.ts", "remotes.ts", "filters.ts", "setup.ts"],
      reporter: ["text"],
      thresholds: { lines: 100, branches: 100, functions: 100, statements: 100 },
    },
  },
});
