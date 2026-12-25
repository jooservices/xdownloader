import { act, cleanup, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { registerShell, useInstall } from "./pwa.ts";

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

function agent(text: string, standalone?: boolean) {
  vi.spyOn(navigator, "userAgent", "get").mockReturnValue(text);
  Object.defineProperty(navigator, "standalone", { value: standalone, configurable: true });
}

const DESKTOP = "Mozilla/5.0 (X11; Linux x86_64) Chrome/140";
const IPHONE = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) Safari/605";

function offer(outcome: "accepted" | "dismissed") {
  const event = new Event("beforeinstallprompt", { cancelable: true });
  const prompt = vi.fn(async () => undefined);
  Object.assign(event, { prompt, userChoice: Promise.resolve({ outcome }) });
  return { event, prompt };
}

beforeEach(() => agent(DESKTOP));

test("nothing is offered until the browser says the app can be installed", () => {
  const { result } = renderHook(() => useInstall());
  expect(result.current.kind).toBe("none");
});

test("beforeinstallprompt gives the install button and keeps the browser's own bar away", async () => {
  const { result } = renderHook(() => useInstall());
  const { event, prompt } = offer("accepted");
  act(() => void window.dispatchEvent(event));
  expect(event.defaultPrevented).toBe(true);
  expect(result.current.kind).toBe("prompt");
  await act(async () => result.current.install());
  expect(prompt).toHaveBeenCalled();
  expect(result.current.kind).toBe("none");
});

test("a refused install keeps the button for another try", async () => {
  const { result } = renderHook(() => useInstall());
  const { event } = offer("dismissed");
  act(() => void window.dispatchEvent(event));
  await act(async () => result.current.install());
  expect(result.current.kind).toBe("prompt");
});

test("install without an offer does nothing", async () => {
  const { result } = renderHook(() => useInstall());
  await act(async () => result.current.install());
  expect(result.current.kind).toBe("none");
});

test("when the app is installed the button goes", () => {
  const { result } = renderHook(() => useInstall());
  act(() => void window.dispatchEvent(offer("accepted").event));
  act(() => void window.dispatchEvent(new Event("appinstalled")));
  expect(result.current.kind).toBe("none");
});

test("on iOS a short guide is offered, and not when the app already runs standalone", () => {
  agent(IPHONE, false);
  expect(renderHook(() => useInstall()).result.current.kind).toBe("guide");
  agent(IPHONE, true);
  expect(renderHook(() => useInstall()).result.current.kind).toBe("none");
  agent(IPHONE, undefined);
  expect(renderHook(() => useInstall()).result.current.kind).toBe("guide");
});

test("the listeners go when the view goes", () => {
  const off = vi.spyOn(window, "removeEventListener");
  renderHook(() => useInstall()).unmount();
  expect(off.mock.calls.map((c) => c[0])).toEqual(expect.arrayContaining(["beforeinstallprompt", "appinstalled"]));
});

test("the worker of the shell is registered in a build, and a refusal is not an error of the page", async () => {
  const register = vi.fn(async () => undefined);
  vi.stubGlobal("navigator", { serviceWorker: { register } });
  vi.stubEnv("PROD", true);
  await registerShell();
  expect(register).toHaveBeenCalledWith("/sw.js");
  register.mockRejectedValueOnce(new Error("no"));
  await expect(registerShell()).resolves.toBeUndefined();
});

test("no worker is registered in development or in a browser without workers", async () => {
  const register = vi.fn(async () => undefined);
  vi.stubGlobal("navigator", { serviceWorker: { register } });
  vi.stubEnv("PROD", false);
  await registerShell();
  vi.stubEnv("PROD", true);
  vi.stubGlobal("navigator", {});
  await registerShell();
  expect(register).not.toHaveBeenCalled();
});
