import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { forgetSettings, moduleTarget, queueTarget, useSetting } from "./engine-settings.ts";
import { store } from "./store.ts";
import { replyJson, replyProblem, stubRequest } from "./testkit.ts";

vi.mock("./events.ts", () => ({ getClient: () => ({ start: () => undefined, retry: () => undefined }), subscribe: () => () => undefined }));
stubRequest();
let routes: Record<string, (request: Request) => Response | Promise<Response>>;
let reads: number;

function settings(value: object, etag = '"1"'): Response {
  const reply = replyJson({ schema: {}, value });
  reply.headers.set("ETag", etag);
  return reply;
}

beforeEach(() => {
  forgetSettings();
  routes = {};
  reads = 0;
  store.setConnection("open");
  vi.stubGlobal("fetch", async (request: Request) => {
    const route = routes[`${request.method} ${new URL(request.url).pathname}`];
    if (route === undefined) {
      throw new TypeError("no answer");
    }
    return route(request);
  });
});

afterEach(cleanup);

test("a target is the same object each time", () => {
  expect(moduleTarget("core")).toBe(moduleTarget("core"));
  expect(queueTarget("main")).toBe(queueTarget("main"));
  expect(moduleTarget("core")).not.toBe(moduleTarget("library"));
});

test("controls that mount together share one read of the module", async () => {
  routes["GET /api/v1/modules/core/settings"] = () => (reads += 1, settings({ tries: 10, http2: true }));
  const both = renderHook(() => [useSetting<number>(moduleTarget("core"), "tries"), useSetting<boolean>(moduleTarget("core"), "http2")] as const);
  await waitFor(() => expect(both.result.current[0].ready).toBe(true));
  expect(both.result.current.map((s) => s.value)).toEqual([10, true]);
  expect(reads).toBe(1);
});

test("a value is saved with the ETag and read again", async () => {
  let value = { tries: 10 };
  let seen: { etag: string | null; type: string | null; body: unknown } | undefined;
  routes["GET /api/v1/modules/core/settings"] = () => settings(value, `"${value.tries}"`);
  routes["PATCH /api/v1/modules/core/settings"] = async (request) => {
    seen = { etag: request.headers.get("If-Match"), type: request.headers.get("Content-Type"), body: await request.json() };
    value = { tries: 11 };
    return replyJson({ value });
  };
  const { result } = renderHook(() => useSetting<number>(moduleTarget("core"), "tries"));
  await waitFor(() => expect(result.current.ready).toBe(true));
  let saved: unknown;
  await act(async () => void (saved = await result.current.save(11)));
  expect(saved).toEqual({ kind: "saved" });
  expect(seen).toEqual({ etag: '"10"', type: "application/merge-patch+json", body: { tries: 11 } });
  expect(result.current.value).toBe(11);
});

test("a module without an ETag is saved with an empty one", async () => {
  routes["GET /api/v1/modules/core/settings"] = () => replyJson({ schema: {}, value: { tries: 1 } });
  let etag: string | null = null;
  routes["PATCH /api/v1/modules/core/settings"] = (request) => ((etag = request.headers.get("If-Match")), replyJson({ value: {} }));
  const { result } = renderHook(() => useSetting<number>(moduleTarget("core"), "tries"));
  await waitFor(() => expect(result.current.ready).toBe(true));
  await act(async () => void (await result.current.save(2)));
  expect(etag).toBe("");
});

test("an old revision is a conflict and the value is read again; other refusals carry their code", async () => {
  let value = { tries: 10 };
  routes["GET /api/v1/modules/core/settings"] = () => settings(value);
  routes["PATCH /api/v1/modules/core/settings"] = () => replyProblem(412, "revision.old");
  const { result } = renderHook(() => useSetting<number>(moduleTarget("core"), "tries"));
  await waitFor(() => expect(result.current.ready).toBe(true));
  value = { tries: 12 };
  let saved: unknown;
  await act(async () => void (saved = await result.current.save(11)));
  expect(saved).toEqual({ kind: "conflict" });
  expect(result.current.value).toBe(12);
  routes["PATCH /api/v1/modules/core/settings"] = () => replyProblem(422, "setting.invalid");
  await act(async () => void (saved = await result.current.save(11)));
  expect(saved).toEqual({ kind: "failed", code: "setting.invalid" });
  routes["PATCH /api/v1/modules/core/settings"] = () => new Response(JSON.stringify({ type: "x", status: 422, code: "setting.invalid", values: { field: "tries" }, request_id: "r" }), {
    status: 422,
    headers: { "content-type": "application/problem+json" },
  });
  await act(async () => void (saved = await result.current.save(11)));
  expect(saved).toEqual({ kind: "failed", code: "setting.invalid", values: { field: "tries" } });
  routes["PATCH /api/v1/modules/core/settings"] = () => Promise.reject(new TypeError("down"));
  await act(async () => void (saved = await result.current.save(11)));
  expect(saved).toEqual({ kind: "failed", code: "engine.unreachable" });
});

test("a queue is read from the list and saved with its revision", async () => {
  const queue = { id: "main", name: "main", files_at_once: 3, per_site: null, bytes_per_sec: null, paused: false, waiting: 0, revision: 4 };
  routes["GET /api/v1/queues"] = () => replyJson([queue]);
  let seen: { etag: string | null; body: unknown } | undefined;
  routes["PATCH /api/v1/queues/main"] = async (request) => {
    seen = { etag: request.headers.get("If-Match"), body: await request.json() };
    return replyJson(queue);
  };
  const { result } = renderHook(() => useSetting<number>(queueTarget("main"), "files_at_once"));
  await waitFor(() => expect(result.current.value).toBe(3));
  await act(async () => void (await result.current.save(5)));
  expect(seen).toEqual({ etag: '"4"', body: { files_at_once: 5 } });
});

test("nothing is ready while the engine is closed, or has no such module, queue or answer", async () => {
  const answered: string[] = [];
  routes["GET /api/v1/modules/core/settings"] = () => (answered.push("core"), new Response(null, { status: 204 }));
  routes["GET /api/v1/queues"] = () => (answered.push("queues"), new Response(null, { status: 204 }));
  routes["GET /api/v1/modules/library/settings"] = () => (answered.push("library"), replyProblem(500));
  const core = renderHook(() => useSetting<number>(moduleTarget("core"), "tries"));
  const queue = renderHook(() => useSetting<number>(queueTarget("main"), "files_at_once"));
  const library = renderHook(() => useSetting<number>(moduleTarget("library"), "checksum"));
  await waitFor(() => expect(answered.sort()).toEqual(["core", "library", "queues"]));
  await act(async () => undefined);
  expect([core, queue, library].map((hook) => hook.result.current.ready)).toEqual([false, false, false]);
  act(() => store.setConnection("engine_stopped"));
  expect(core.result.current.ready).toBe(false);
});

test("an answer that is not a success and not a Problem is a failure", async () => {
  routes["GET /api/v1/modules/core/settings"] = () => settings({ tries: 10 });
  routes["PATCH /api/v1/modules/core/settings"] = () => new Response("<html>", { status: 503, headers: { "content-type": "text/html" } });
  routes["GET /api/v1/queues"] = () => replyJson([{ id: "main", name: "main", files_at_once: 3, per_site: null, bytes_per_sec: null, paused: false, waiting: 0, revision: 1 }]);
  routes["PATCH /api/v1/queues/main"] = () => new Response(null, { status: 503 });
  const module = renderHook(() => useSetting<number>(moduleTarget("core"), "tries"));
  const queue = renderHook(() => useSetting<number>(queueTarget("main"), "files_at_once"));
  await waitFor(() => expect(module.result.current.ready && queue.result.current.ready).toBe(true));
  let saved: unknown[] = [];
  await act(async () => void (saved = [await module.result.current.save(11), await queue.result.current.save(4)]));
  expect(saved).toEqual([{ kind: "failed", code: "engine.unreachable" }, { kind: "failed", code: "engine.unreachable" }]);
  expect(module.result.current.value).toBe(10);
});

test("when the value cannot be read again after a save, the old value and ETag are dropped", async () => {
  let readable = true;
  let etag: string | null = null;
  routes["GET /api/v1/modules/core/settings"] = () => (readable ? settings({ tries: 10 }) : replyProblem(500));
  routes["PATCH /api/v1/modules/core/settings"] = (request) => ((etag = request.headers.get("If-Match")), (readable = false), replyJson({ value: {} }));
  const { result } = renderHook(() => useSetting<number>(moduleTarget("core"), "tries"));
  await waitFor(() => expect(result.current.ready).toBe(true));
  let saved: unknown;
  await act(async () => void (saved = await result.current.save(11)));
  expect(saved).toEqual({ kind: "saved" });
  expect(etag).toBe('"1"');
  expect(result.current.ready).toBe(false);
  expect(result.current.value).toBeUndefined();
  await act(async () => void (saved = await result.current.save(12)));
  expect(saved).toEqual({ kind: "saved" });
  expect(etag).toBe("");
});

test("a read is held until the caller asks for it", async () => {
  let reads = 0;
  routes["GET /api/v1/modules/core/settings"] = () => (reads += 1, settings({ tries: 10 }));
  const view = renderHook(({ ask }) => useSetting<number>(moduleTarget("core"), "tries", ask), { initialProps: { ask: false } });
  await act(() => Promise.resolve());
  expect(reads).toBe(0);
  expect(view.result.current.ready).toBe(false);
  view.rerender({ ask: true });
  await waitFor(() => expect(view.result.current.value).toBe(10));
  expect(reads).toBe(1);
});

test("a read that is still open cannot replace the value a save has stored", async () => {
  let release: (response: Response) => void = () => undefined;
  let reads = 0;
  routes["GET /api/v1/modules/core/settings"] = () => {
    reads += 1;
    return reads === 1 ? settings({ tries: 1 }, '"1"') : new Promise<Response>((resolve) => void (release = resolve));
  };
  routes["PATCH /api/v1/modules/core/settings"] = () => {
    routes["GET /api/v1/modules/core/settings"] = () => settings({ tries: 9 }, '"2"');
    return replyJson({ value: {} });
  };
  const view = renderHook(() => useSetting<number>(moduleTarget("core"), "tries"));
  await waitFor(() => expect(view.result.current.value).toBe(1));
  const later = renderHook(() => useSetting<number>(moduleTarget("core"), "tries"));
  await waitFor(() => expect(reads).toBe(2));
  let saved: unknown;
  await act(async () => void (saved = await view.result.current.save(9)));
  expect(saved).toEqual({ kind: "saved" });
  expect(view.result.current.value).toBe(9);
  await act(async () => release(settings({ tries: 1 }, '"1"')));
  expect(view.result.current.value).toBe(9);
  expect(later.result.current.value).toBe(9);
});

test("a read that ends after the store was forgotten is dropped", async () => {
  let release: ((response: Response) => void) | undefined;
  routes["GET /api/v1/modules/core/settings"] = () => new Promise<Response>((resolve) => void (release = resolve));
  const pending = renderHook(() => useSetting<number>(moduleTarget("core"), "tries"));
  await waitFor(() => expect(release).toBeTypeOf("function"));
  pending.unmount();
  forgetSettings();
  const held = renderHook(() => useSetting<number>(moduleTarget("core"), "tries", false));
  await act(async () => release?.(settings({ tries: 4 }, '"1"')));
  expect(held.result.current.ready).toBe(false);
  expect(held.result.current.value).toBeUndefined();
});

test("saves of one target go in turn, each with the ETag that the one before has left; other targets are free", async () => {
  let version = 1;
  const patches: { etag: string | null; body: unknown }[] = [];
  routes["GET /api/v1/modules/core/settings"] = () => settings({ tries: version }, `"v${version}"`);
  routes["PATCH /api/v1/modules/core/settings"] = async (request) => {
    patches.push({ etag: request.headers.get("If-Match"), body: await request.json() });
    await Promise.resolve();
    version += 1;
    return replyJson({ value: {} });
  };
  routes["GET /api/v1/modules/library/settings"] = () => settings({ checksum: true });
  routes["PATCH /api/v1/modules/library/settings"] = async (request) => (patches.push({ etag: request.headers.get("If-Match"), body: await request.json() }), replyJson({ value: {} }));
  const both = renderHook(() => [useSetting<number>(moduleTarget("core"), "tries"), useSetting<boolean>(moduleTarget("library"), "checksum")] as const);
  await waitFor(() => expect(both.result.current.every((s) => s.ready)).toBe(true));
  let saved: unknown[] = [];
  await act(async () => void (saved = await Promise.all([both.result.current[0].save(5), both.result.current[0].save(6), both.result.current[1].save(false)])));
  expect(saved).toEqual([{ kind: "saved" }, { kind: "saved" }, { kind: "saved" }]);
  expect(patches.filter((p) => "tries" in (p.body as object))).toEqual([
    { etag: '"v1"', body: { tries: 5 } },
    { etag: '"v2"', body: { tries: 6 } },
  ]);
  expect(patches.find((p) => "checksum" in (p.body as object))).toEqual({ etag: '"1"', body: { checksum: false } });
});
