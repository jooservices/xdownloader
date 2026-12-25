import { expect, test } from "vitest";
import config, { entryName } from "./vite.config.ts";

test("the build goes to dist", () => {
  expect(config.build?.outDir).toBe("dist");
});

test("sample mode uses Vite's built-in mode and has no injected CLI flag", () => {
  expect(config.define).toBeUndefined();
});

test("the events worker is built as a module file, never inlined", () => {
  expect(config.worker?.format).toBe("es");
});

test("no inline script is put in the page: the CSP default-src 'self' would block it", () => {
  expect(config.build?.modulePreload).toEqual({ polyfill: false });
});

test("the worker of the shell is built as /sw.js and the rest with a hash", () => {
  expect(entryName({ name: "sw" })).toBe("sw.js");
  expect(entryName({ name: "index" })).toBe("assets/[name]-[hash].js");
  expect(config.build?.rollupOptions?.input).toEqual({ index: "index.html", sw: "sw.ts" });
});
