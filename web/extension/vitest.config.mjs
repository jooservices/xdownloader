import { defineConfig } from "vitest/config";

export default defineConfig({
  test: {
    // ?raw CSS is a string. Without this, Vitest replaces every .css import with "".
    css: true,
    exclude: ["e2e/**/*.e2e.test.ts", "node_modules/**"],
    coverage: {
      provider: "v8",
      include: [
        "bridge/port.ts",
        "capture/handoff.ts",
        "capture/challenge.ts",
        "capture/relay.ts",
        "capture/images.ts",
        "capture/menus.ts",
        "capture/rescan.ts",
        "capture/scroll.ts",
        "capture/context.ts",
        "capture/proxy.ts",
        "capture/key.ts",
        "capture/offer.ts",
        "capture/notice.ts",
        "capture/live.ts",
        "capture/inline.ts",
        "capture/form.ts",
        "capture/policy.ts",
        "entrypoints/popup/inline.ts",
        "entrypoints/popup/missed.ts",
        "entrypoints/popup/NotCaught.tsx",
        "entrypoints/caught.content.tsx",
        "entrypoints/popup/count.ts",
        "media/detect.ts",
        "media/index.ts",
        "browsers/index.ts",
        "e2e/build-web.ts",
        "permissions/options.ts",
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
