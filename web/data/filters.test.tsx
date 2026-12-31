import { act, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { createSavedFilter, deleteSavedFilter, updateSavedFilter, useTags } from "./filters.ts";
import { useSavedFilters } from "./frame.ts";
import { replyJson, replyProblem } from "./testkit.ts";

type Seen = { method: string; path: string; body: unknown };
let seen: Seen[] = [];
let routes: Record<string, (request: Seen) => Response>;

beforeEach(() => {
  seen = [];
  routes = {};
  vi.stubGlobal("fetch", async (request: Request) => {
    const text = await request.text();
    const entry: Seen = { method: request.method, path: new URL(request.url).pathname, body: text === "" ? undefined : JSON.parse(text) };
    seen.push(entry);
    const route = routes[`${entry.method} ${entry.path}`];
    if (route === undefined) {
      throw new TypeError("no answer");
    }
    return route(entry);
  });
});

afterEach(() => {
  vi.unstubAllGlobals();
});

test("useTags reads GET /tags only when enabled and returns empty on failure", async () => {
  routes["GET /api/v1/tags"] = () => replyJson([{ name: "Linux", count: 3 }]);
  const off = renderHook(() => useTags(false));
  await act(async () => undefined);
  expect(off.result.current).toEqual([]);
  expect(seen).toEqual([]);

  const on = renderHook(({ enabled }) => useTags(enabled), { initialProps: { enabled: true } });
  await waitFor(() => expect(on.result.current).toEqual([{ name: "Linux", count: 3 }]));
  expect(seen).toHaveLength(1);

  on.rerender({ enabled: false });
  expect(on.result.current).toEqual([]);

  routes["GET /api/v1/tags"] = () => replyProblem(500);
  const bad = renderHook(() => useTags(true));
  await act(async () => undefined);
  expect(bad.result.current).toEqual([]);

  routes["GET /api/v1/tags"] = () => new Response(null, { status: 204 });
  const empty = renderHook(() => useTags(true));
  await act(async () => undefined);
  expect(empty.result.current).toEqual([]);
});

test("createSavedFilter, updateSavedFilter and deleteSavedFilter send the API calls and refresh useSavedFilters", async () => {
  let stored = [{ id: "sf_1", name: "Từ Blender", filter: "site:blender.org", pinned: true }];
  routes["GET /api/v1/saved-filters"] = () => replyJson(stored);
  routes["POST /api/v1/saved-filters"] = (req) => {
    const body = req.body as { name: string; filter: string; pinned: boolean };
    const created = { id: "sf_2", ...body };
    stored = [...stored, created];
    return replyJson(created, 201);
  };
  routes["PATCH /api/v1/saved-filters/sf_2"] = (req) => {
    const patch = req.body as Partial<{ name: string; filter: string; pinned: boolean }>;
    stored = stored.map((item) => (item.id === "sf_2" ? { ...item, ...patch } : item));
    return replyJson(stored[1]);
  };
  routes["DELETE /api/v1/saved-filters/sf_2"] = () => {
    stored = stored.filter((item) => item.id !== "sf_2");
    return new Response(null, { status: 204 });
  };

  const view = renderHook(() => useSavedFilters());
  await waitFor(() => expect(view.result.current).toHaveLength(1));

  expect(await createSavedFilter({ name: "Xiph", filter: "site:media.xiph.org", pinned: true })).toEqual({ kind: "saved" });
  await waitFor(() => expect(view.result.current).toHaveLength(2));
  expect(seen.find((entry) => entry.method === "POST")?.body).toEqual({ name: "Xiph", filter: "site:media.xiph.org", pinned: true });

  expect(await updateSavedFilter("sf_2", { name: "Xiph HD", filter: "site:media.xiph.org,size_from:100000000", pinned: false })).toEqual({ kind: "saved" });
  await waitFor(() => expect(view.result.current[1]).toMatchObject({ name: "Xiph HD", pinned: false }));

  expect(await deleteSavedFilter("sf_2")).toEqual({ kind: "saved" });
  await waitFor(() => expect(view.result.current).toHaveLength(1));
  view.unmount();
});

test("saved filter writes report ProblemError codes and unreachable failures", async () => {
  routes["POST /api/v1/saved-filters"] = () => replyProblem(422, "filter.invalid");
  expect(await createSavedFilter({ name: "Bad", filter: "x:1", pinned: true })).toEqual({ kind: "failed", code: "filter.invalid" });

  routes["PATCH /api/v1/saved-filters/sf_missing"] = () => replyProblem(404, "filter.missing");
  expect(await updateSavedFilter("sf_missing", { name: "Gone" })).toEqual({ kind: "failed", code: "filter.missing" });

  routes["DELETE /api/v1/saved-filters/sf_bad"] = () => new Response("oops", { status: 500 });
  expect(await deleteSavedFilter("sf_bad")).toEqual({ kind: "failed", code: "answer.empty" });

  expect(await deleteSavedFilter("sf_down")).toEqual({ kind: "failed", code: "engine.unreachable" });
});
