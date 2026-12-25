import { cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { readModuleSettings, readModules, useModuleSettings, useModules } from "./modules.ts";
import { replyJson, replyProblem, stubRequest } from "./testkit.ts";

stubRequest();
const core = { id: "core", name: "Core", enabled: true, state: "running", needs: [], failure: null };
let routes: Record<string, () => Response | Promise<Response>>;

beforeEach(() => {
  routes = {};
  vi.stubGlobal("fetch", async (request: Request) => {
    const route = routes[`${request.method} ${new URL(request.url).pathname}`];
    if (route === undefined) {
      throw new TypeError("no answer");
    }
    return route();
  });
});

afterEach(cleanup);

test("the modules are read from the engine", async () => {
  routes["GET /api/v1/modules"] = () => replyJson([core]);
  expect(await readModules()).toEqual([core]);
  const { result } = renderHook(() => useModules());
  await waitFor(() => expect(result.current).toEqual([core]));
});

test("an engine with no module answer gives an empty list", async () => {
  routes["GET /api/v1/modules"] = () => new Response(null, { status: 204 });
  expect(await readModules()).toEqual([]);
});

test("the settings come with their schema, values and ETag", async () => {
  routes["GET /api/v1/modules/core/settings"] = () => {
    const reply = replyJson({ schema: { type: "object" }, value: { a: 1 } });
    reply.headers.set("ETag", '"7"');
    return reply;
  };
  expect(await readModuleSettings("core")).toEqual({ schema: { type: "object" }, value: { a: 1 }, etag: '"7"' });
  const { result } = renderHook(() => useModuleSettings("core"));
  await waitFor(() => expect(result.current?.etag).toBe('"7"'));
});

test("settings without an ETag header have a null ETag", async () => {
  routes["GET /api/v1/modules/core/settings"] = () => replyJson({ schema: {}, value: {} });
  expect((await readModuleSettings("core"))?.etag).toBeNull();
});

test("an empty answer gives no settings", async () => {
  routes["GET /api/v1/modules/core/settings"] = () => new Response(null, { status: 204 });
  expect(await readModuleSettings("core")).toBeUndefined();
});

test("a missing module stays unknown and the hook does not fail", async () => {
  routes["GET /api/v1/modules/gone/settings"] = () => replyProblem(404, "module.missing");
  await expect(readModuleSettings("gone")).rejects.toThrow();
  const { result } = renderHook(() => useModuleSettings("gone"));
  await new Promise((done) => setTimeout(done, 0));
  expect(result.current).toBeUndefined();
});

test("an answer that comes after the view is gone is ignored, and a new id starts again", async () => {
  let release: (reply: Response) => void = () => undefined;
  routes["GET /api/v1/modules/core/settings"] = () => new Promise<Response>((done) => void (release = done));
  routes["GET /api/v1/modules/other/settings"] = () => replyJson({ schema: {}, value: { b: 2 } });
  const { result, rerender, unmount } = renderHook(({ id }) => useModuleSettings(id), { initialProps: { id: "core" } });
  rerender({ id: "other" });
  await waitFor(() => expect(result.current?.value).toEqual({ b: 2 }));
  release(replyJson({ schema: {}, value: { late: true } }));
  await new Promise((done) => setTimeout(done, 0));
  expect(result.current?.value).toEqual({ b: 2 });
  unmount();
});
