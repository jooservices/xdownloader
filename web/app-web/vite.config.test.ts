import { expect, test } from "vitest";
import config, { isSample } from "./vite.config.ts";

test("isSample reads the --sample flag", () => {
  expect(isSample(["node", "vite", "--sample"])).toBe(true);
  expect(isSample(["node", "vite"])).toBe(false);
});

test("the build goes to dist", () => {
  expect(config.build?.outDir).toBe("dist");
});
