import { afterEach, beforeEach, expect, test, vi } from "vitest";

// jsdom has no Web Locks on some Node versions (the CI one): the page asks for the leader lock of the events, so give it one that never answers.
beforeEach(() => {
  Object.defineProperty(navigator, "locks", { configurable: true, value: { request: () => new Promise<void>(() => undefined) } });
});

afterEach(() => {
  Reflect.deleteProperty(navigator, "locks");
  vi.doUnmock("./sample-mode.ts");
  vi.unstubAllEnvs();
  vi.resetModules();
  document.body.innerHTML = "";
  window.history.pushState({}, "", "/");
});

test("main mounts the app into #root", async () => {
  document.body.innerHTML = '<div id="root"></div>';
  window.history.pushState({}, "", "/downloads/dl_1/log");
  await import("./main.tsx");
  await vi.waitFor(() => {
    expect(document.querySelector("h1")?.textContent).toBe("xDownloader");
  });
});

test("main does nothing without #root", async () => {
  await import("./main.tsx");
  expect(document.body.innerHTML).toBe("");
});

test("main installs the sample data before mounting when Vite selects sample mode", async () => {
  const install = vi.fn();
  vi.doMock("./sample-mode.ts", () => ({ installSampleData: install }));
  vi.stubEnv("MODE", "sample");
  document.body.innerHTML = "";
  await import("./main.tsx");
  expect(install).toHaveBeenCalledWith(globalThis);
});

test("main registers the worker of the shell", async () => {
  const register = vi.fn(async () => undefined);
  vi.stubGlobal("navigator", { ...navigator, serviceWorker: { register } });
  vi.stubEnv("PROD", true);
  await import("./main.tsx");
  expect(register).toHaveBeenCalledWith("/sw.js");
  vi.unstubAllGlobals();
  vi.unstubAllEnvs();
});
