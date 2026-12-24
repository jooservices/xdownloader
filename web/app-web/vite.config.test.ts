import { expect, test } from "vitest";
import config, { isSample } from "./vite.config.ts";

test("isSample reads the --sample flag", () => {
  expect(isSample(["node", "vite", "--sample"])).toBe(true);
  expect(isSample(["node", "vite"])).toBe(false);
});

test("the build goes to dist", () => {
  expect(config.build?.outDir).toBe("dist");
});

test("the events worker is built as a module file, never inlined", () => {
  expect(config.worker?.format).toBe("es");
});

test("no inline script is put in the page: the CSP default-src 'self' would block it", () => {
  expect(config.build?.modulePreload).toEqual({ polyfill: false });
});
