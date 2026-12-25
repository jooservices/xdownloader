import { act, cleanup, render, renderHook, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { forgetSettings } from "./engine-settings.ts";
import { ACCENTS, pauseAll, throttle, useCapabilities, usePreferences, useSavedFilters, useSpeedLimit, useSummary } from "./frame.ts";
import { store } from "./store.ts";
import { replyJson, replyProblem } from "./testkit.ts";

const handlers = new Set<() => void>();
vi.mock("./events.ts", () => ({
  getClient: () => ({ start: () => undefined, retry: () => undefined }),
  subscribe: (_kinds: string[], fn: () => void) => {
    handlers.add(fn);
    return () => void handlers.delete(fn);
  },
}));

const counts = { all: 9, running: 2, queued: 1, paused: 1, completed: 4, attention: 1 };
const summary = (bytes = 1000) => ({ bytes_per_sec: bytes, counts });
const prefs = { language: "vi", theme: "light", text_size: "normal", speed_unit: "MB/s", mode: "simple", columns: [], toolbar: [], sound: true, ask_before_adding: true, notify_when_done: true, ask_before_removing: true };

type Seen = { method: string; path: string; headers: Headers; body: unknown };
let seen: Seen[] = [];
let routes: Record<string, (request: Seen) => Response>;

beforeEach(() => {
  forgetSettings();
  seen = [];
  handlers.clear();
  store.setConnection("open");
  routes = { "GET /api/v1/modules": () => replyJson([{ id: "core", name: "Core", enabled: true, state: "running", needs: [], failure: null }]) };
  vi.stubGlobal("fetch", async (request: Request) => {
    const text = await request.text();
    const entry: Seen = { method: request.method, path: new URL(request.url).pathname, headers: request.headers, body: text === "" ? undefined : JSON.parse(text) };
    seen.push(entry);
    const route = routes[`${entry.method} ${entry.path}`];
    if (route === undefined) {
      throw new TypeError("no answer");
    }
    return route(entry);
  });
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

const calls = (path: string) => seen.filter((s) => s.path === path);

test("throttle runs at once, then at most once in the wait and keeps the last ask", () => {
  vi.useFakeTimers();
  const run = vi.fn();
  const gate = throttle(run, 1000);
  gate.call();
  expect(run).toHaveBeenCalledTimes(1);
  gate.call();
  gate.call();
  expect(run).toHaveBeenCalledTimes(1);
  vi.advanceTimersByTime(999);
  expect(run).toHaveBeenCalledTimes(1);
  vi.advanceTimersByTime(1);
  expect(run).toHaveBeenCalledTimes(2);
  vi.advanceTimersByTime(5000);
  gate.call();
  expect(run).toHaveBeenCalledTimes(3);
});

test("throttle cancel drops a waiting call", () => {
  vi.useFakeTimers();
  const run = vi.fn();
  const gate = throttle(run, 1000);
  gate.call();
  gate.call();
  gate.cancel();
  gate.cancel();
  vi.advanceTimersByTime(5000);
  expect(run).toHaveBeenCalledTimes(1);
});

test("useSummary is unknown until the engine answers, then gives the numbers", async () => {
  let answer = (): Response => replyJson(summary());
  routes["GET /api/v1/summary"] = () => answer();
  const view = renderHook(() => useSummary());
  expect(view.result.current).toBeUndefined();
  await waitFor(() => expect(view.result.current?.counts.all).toBe(9));
  answer = () => replyJson(summary(5));
  expect(view.result.current?.bytes_per_sec).toBe(1000);
});

test("useSummary reloads on every event, at most once a second", async () => {
  routes["GET /api/v1/summary"] = () => replyJson(summary());
  vi.useFakeTimers({ shouldAdvanceTime: true });
  const view = renderHook(() => useSummary());
  await waitFor(() => expect(calls("/api/v1/summary")).toHaveLength(1));
  act(() => {
    handlers.forEach((fn) => fn());
    handlers.forEach((fn) => fn());
    handlers.forEach((fn) => fn());
  });
  expect(calls("/api/v1/summary")).toHaveLength(1);
  await act(() => vi.advanceTimersByTimeAsync(1100));
  expect(calls("/api/v1/summary")).toHaveLength(2);
  view.unmount();
  expect(handlers.size).toBe(0);
});

test("useSummary keeps the old numbers when a reload fails and waits while the engine is away", async () => {
  routes["GET /api/v1/summary"] = () => replyJson(summary());
  const view = renderHook(() => useSummary());
  await waitFor(() => expect(view.result.current?.counts.all).toBe(9));
  routes["GET /api/v1/summary"] = () => replyProblem(500);
  act(() => store.setConnection("engine_stopped"));
  expect(handlers.size).toBe(0);
  expect(view.result.current?.counts.all).toBe(9);
  act(() => store.setConnection("open"));
  await waitFor(() => expect(calls("/api/v1/summary")).toHaveLength(2));
  expect(view.result.current?.counts.all).toBe(9);
});

test("useSummary does not write after it was left", async () => {
  let release: (r: Response) => void = () => undefined;
  routes["GET /api/v1/summary"] = () => release as unknown as Response;
  vi.stubGlobal("fetch", () => new Promise<Response>((resolve) => void (release = resolve)));
  const view = renderHook(() => useSummary());
  view.unmount();
  release(replyJson(summary()));
  await Promise.resolve();
  expect(view.result.current).toBeUndefined();
});

test("useCapabilities reads once and has() says what the engine can do", async () => {
  routes["GET /api/v1/capabilities"] = () => replyJson({ version: "1", api: "v1", modules: [], capabilities: ["system.open"], conflicts: [], local: true, user: { name: "a", role: "admin" } });
  const view = renderHook(() => useCapabilities());
  expect(view.result.current).toBeUndefined();
  await waitFor(() => expect(view.result.current?.capabilities).toEqual(["system.open"]));
  expect(calls("/api/v1/capabilities")).toHaveLength(1);
});

test("useCapabilities stays unknown when the engine does not answer", async () => {
  const view = renderHook(() => useCapabilities());
  await act(() => Promise.resolve());
  expect(view.result.current).toBeUndefined();
});

test("useSavedFilters gives the list, and nothing while the route is missing", async () => {
  routes["GET /api/v1/saved-filters"] = () => replyJson([{ id: "f1", name: "Blender", filter: "site:blender", pinned: true }]);
  const view = renderHook(() => useSavedFilters());
  expect(view.result.current).toEqual([]);
  await waitFor(() => expect(view.result.current).toHaveLength(1));
  routes["GET /api/v1/saved-filters"] = () => replyProblem(404);
  const none = renderHook(() => useSavedFilters());
  await act(() => Promise.resolve());
  expect(none.result.current).toEqual([]);
  routes["GET /api/v1/saved-filters"] = () => new Response(null, { status: 204 });
  const empty = renderHook(() => useSavedFilters());
  await act(() => Promise.resolve());
  expect(empty.result.current).toEqual([]);
});

const settings = (extra: Record<string, unknown> = {}) => replyJson({ schema: {}, value: { bytes_per_sec: null, speed_presets: [1_000_000, 5_000_000, null], ...extra } });
function withEtag(response: Response, etag: string): Response {
  response.headers.set("ETag", etag);
  return response;
}

test("useSpeedLimit reads the limit and the presets of the core module", async () => {
  routes["GET /api/v1/modules/core/settings"] = () => withEtag(settings({ bytes_per_sec: 5_000_000 }), '"3"');
  const view = renderHook(() => useSpeedLimit());
  expect(view.result.current.ready).toBe(false);
  await waitFor(() => expect(view.result.current.limit).toBe(5_000_000));
  expect(view.result.current.ready).toBe(true);
  expect(view.result.current.presets).toEqual([1_000_000, 5_000_000, null]);
});

test("useSpeedLimit falls back to the default presets when the engine lists none", async () => {
  routes["GET /api/v1/modules/core/settings"] = () => replyJson({ schema: {}, value: {} });
  const view = renderHook(() => useSpeedLimit());
  await waitFor(() => expect(view.result.current.ready).toBe(true));
  expect(view.result.current.limit).toBeNull();
  expect(view.result.current.presets).toEqual([1_000_000, 5_000_000, null]);
});

test("useSpeedLimit sends a merge patch with the revision it read and reads the new value", async () => {
  let value: number | null = null;
  let etag = '"1"';
  routes["GET /api/v1/modules/core/settings"] = () => withEtag(settings({ bytes_per_sec: value }), etag);
  routes["PATCH /api/v1/modules/core/settings"] = (r) => {
    value = (r.body as { bytes_per_sec: number }).bytes_per_sec;
    etag = '"2"';
    return replyJson({ value: { bytes_per_sec: value } });
  };
  const view = renderHook(() => useSpeedLimit());
  await waitFor(() => expect(view.result.current.ready).toBe(true));
  let saved;
  await act(async () => void (saved = await view.result.current.set(1_000_000)));
  expect(saved).toEqual({ kind: "saved" });
  const patch = calls("/api/v1/modules/core/settings").find((s) => s.method === "PATCH");
  expect(patch?.body).toEqual({ bytes_per_sec: 1_000_000 });
  expect(patch?.headers.get("if-match")).toBe('"1"');
  expect(patch?.headers.get("content-type")).toBe("application/merge-patch+json");
  expect(view.result.current.limit).toBe(1_000_000);
});

test("useSpeedLimit says conflict on 412 and failed on other answers", async () => {
  routes["GET /api/v1/modules/core/settings"] = () => settings();
  const view = renderHook(() => useSpeedLimit());
  await waitFor(() => expect(view.result.current.ready).toBe(true));
  routes["PATCH /api/v1/modules/core/settings"] = () => replyProblem(412, "revision.old");
  expect(await view.result.current.set(1)).toEqual({ kind: "conflict" });
  routes["PATCH /api/v1/modules/core/settings"] = () => replyProblem(422, "setting.invalid");
  expect(await view.result.current.set(1)).toEqual({ kind: "failed", code: "setting.invalid" });
  delete routes["PATCH /api/v1/modules/core/settings"];
  expect(await view.result.current.set(1)).toEqual({ kind: "failed", code: "engine.unreachable" });
});

test("useSpeedLimit stays unknown when the engine gives no settings", async () => {
  routes["GET /api/v1/modules/core/settings"] = () => new Response(null, { status: 204 });
  const view = renderHook(() => useSpeedLimit());
  await act(() => Promise.resolve());
  expect(view.result.current.ready).toBe(false);
});

test("useSpeedLimit asks nothing of core while the engine has no such module", async () => {
  routes["GET /api/v1/modules"] = () => replyJson([{ id: "http", name: "HTTP", enabled: true, state: "running", needs: [], failure: null }]);
  const view = renderHook(() => useSpeedLimit());
  await waitFor(() => expect(calls("/api/v1/modules")).toHaveLength(1));
  await act(() => Promise.resolve());
  expect(view.result.current.ready).toBe(false);
  expect(calls("/api/v1/modules/core/settings")).toEqual([]);
});

test("useSpeedLimit stays unknown when the engine cannot list its modules", async () => {
  routes["GET /api/v1/modules"] = () => replyProblem(500);
  const view = renderHook(() => useSpeedLimit());
  await waitFor(() => expect(calls("/api/v1/modules")).toHaveLength(1));
  await act(() => Promise.resolve());
  expect(view.result.current.ready).toBe(false);
  expect(calls("/api/v1/modules/core/settings")).toEqual([]);
});

test("useSpeedLimit refuses to change what it has not read", async () => {
  const view = renderHook(() => useSpeedLimit());
  await act(() => Promise.resolve());
  expect(view.result.current).toMatchObject({ ready: false, limit: null, presets: [] });
  expect(await view.result.current.set(1)).toEqual({ kind: "failed", code: "settings.unknown" });
  expect(calls("/api/v1/modules/core/settings").filter((s) => s.method === "PATCH")).toEqual([]);
});

test("usePreferences reads the preferences and changes them with a patch", async () => {
  routes["GET /api/v1/me/preferences"] = () => replyJson(prefs);
  routes["PATCH /api/v1/me/preferences"] = (r) => replyJson({ ...prefs, ...(r.body as object) });
  const view = renderHook(() => usePreferences());
  expect(view.result.current.preferences).toBeUndefined();
  await waitFor(() => expect(view.result.current.preferences?.mode).toBe("simple"));
  let saved;
  await act(async () => void (saved = await view.result.current.change({ mode: "full" })));
  expect(saved).toEqual({ kind: "saved" });
  expect(calls("/api/v1/me/preferences").find((s) => s.method === "PATCH")?.body).toEqual({ mode: "full" });
  expect(view.result.current.preferences?.mode).toBe("full");
});

test("usePreferences reports a refused or lost change", async () => {
  routes["GET /api/v1/me/preferences"] = () => replyJson(prefs);
  const view = renderHook(() => usePreferences());
  await waitFor(() => expect(view.result.current.preferences).toBeDefined());
  routes["PATCH /api/v1/me/preferences"] = () => replyProblem(422, "setting.invalid");
  expect(await view.result.current.change({ mode: "full" })).toEqual({ kind: "failed", code: "setting.invalid" });
  delete routes["PATCH /api/v1/me/preferences"];
  expect(await view.result.current.change({ mode: "full" })).toEqual({ kind: "failed", code: "engine.unreachable" });
  routes["PATCH /api/v1/me/preferences"] = () => new Response(null, { status: 204 });
  expect(await view.result.current.change({ mode: "full" })).toEqual({ kind: "failed", code: "answer.empty" });
});

test("every use of the preferences shares one read and sees the changes of the others", async () => {
  routes["GET /api/v1/me/preferences"] = () => replyJson(prefs);
  routes["PATCH /api/v1/me/preferences"] = (r) => replyJson({ ...prefs, ...(r.body as object) });
  const first = renderHook(() => usePreferences());
  const second = renderHook(() => usePreferences());
  await waitFor(() => expect(second.result.current.preferences?.mode).toBe("simple"));
  expect(calls("/api/v1/me/preferences").filter((s) => s.method === "GET")).toHaveLength(1);
  await act(async () => void (await first.result.current.change({ mode: "full" })));
  expect(second.result.current.preferences?.mode).toBe("full");
  const late = renderHook(() => usePreferences());
  expect(late.result.current.preferences?.mode).toBe("full");
  expect(calls("/api/v1/me/preferences").filter((s) => s.method === "GET")).toHaveLength(1);
});

test("the preferences are forgotten when no view uses them, and read again", async () => {
  routes["GET /api/v1/me/preferences"] = () => replyJson(prefs);
  const view = renderHook(() => usePreferences());
  await waitFor(() => expect(view.result.current.preferences).toBeDefined());
  view.unmount();
  const again = renderHook(() => usePreferences());
  expect(again.result.current.preferences).toBeUndefined();
  await waitFor(() => expect(again.result.current.preferences).toBeDefined());
  expect(calls("/api/v1/me/preferences").filter((s) => s.method === "GET")).toHaveLength(2);
});

test("a read that failed is tried again by the next view, and an answer that comes after the last view left is dropped", async () => {
  const view = renderHook(() => usePreferences());
  await waitFor(() => expect(calls("/api/v1/me/preferences")).toHaveLength(1));
  await act(async () => undefined);
  expect(view.result.current.preferences).toBeUndefined();
  view.unmount();
  let answer: (response: Response) => void = () => undefined;
  routes["GET /api/v1/me/preferences"] = () => new Promise<Response>((resolve) => (answer = resolve)) as unknown as Response;
  const left = renderHook(() => usePreferences());
  await waitFor(() => expect(calls("/api/v1/me/preferences")).toHaveLength(2));
  left.unmount();
  await act(async () => answer(replyJson(prefs)));
  routes["GET /api/v1/me/preferences"] = () => replyJson(prefs);
  const next = renderHook(() => usePreferences());
  expect(next.result.current.preferences).toBeUndefined();
  await waitFor(() => expect(next.result.current.preferences).toBeDefined());
});

test("ACCENTS lists the values of the API", () => {
  expect(ACCENTS).toHaveLength(4);
  expect(new Set(ACCENTS).size).toBe(4);
});

test("pauseAll pauses every download with an empty filter", async () => {
  routes["POST /api/v1/operations"] = () => replyJson({ id: "op_1", state: "running", total: 0, results: [], undo_until: null }, 202);
  expect(await pauseAll()).toEqual({ kind: "saved" });
  expect(calls("/api/v1/operations")[0]?.body).toEqual({ action: "pause", filter: "" });
});

test("pauseAll reports a refusal and an engine that is gone", async () => {
  routes["POST /api/v1/operations"] = () => replyProblem(422, "operation.invalid");
  expect(await pauseAll()).toEqual({ kind: "failed", code: "operation.invalid" });
  delete routes["POST /api/v1/operations"];
  expect(await pauseAll()).toEqual({ kind: "failed", code: "engine.unreachable" });
});

test("a component can show the summary", async () => {
  routes["GET /api/v1/summary"] = () => replyJson(summary());
  function Total() {
    return <p>{useSummary()?.counts.all ?? "?"}</p>;
  }
  render(<Total />);
  expect(screen.getByText("?")).toBeTruthy();
  expect(await screen.findByText("9")).toBeTruthy();
});
