import { act, cleanup, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { readResolution, startResolution, useAddResolvedFiles, useResolution, type Resolution } from "./resolutions.ts";
import { replyJson, replyProblem } from "./testkit.ts";

const sample: Resolution = { id: "res_1", state: "done", title: "download.blender.org", page_url: null, items: [], failure: null };
const operation = { id: "op_1", state: "running", total: 1, results: [], undo_until: null };
const requests: { method: string; path: string; body?: unknown }[] = [];
let answer: (request: Request) => Response | Promise<Response>;

beforeEach(() => {
  requests.length = 0;
  answer = () => replyJson(sample);
  vi.stubGlobal("fetch", (request: Request) => {
    requests.push({ method: request.method, path: new URL(request.url).pathname });
    return answer(request);
  });
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

function Reading(p: { id: string }) {
  const result = useResolution(p.id);
  return <p>{result.state === "ready" ? result.resolution.state : result.state === "failed" ? result.code : result.state}</p>;
}

function Adding(p: { links: { url: string; resolution?: string }[]; onDone(result: unknown): void }) {
  const add = useAddResolvedFiles();
  return <button onClick={() => void add(p.links).then(p.onDone)}>add</button>;
}

async function submit(links: { url: string; resolution?: string }[]) {
  cleanup();
  const onDone = vi.fn();
  render(<Adding links={links} onDone={onDone} />);
  await act(async () => { screen.getByRole("button").click(); await Promise.resolve(); await Promise.resolve(); });
  return onDone.mock.calls[0]?.[0];
}

test("readResolution fetches the named resource and returns it", async () => {
  expect(await readResolution("res_1")).toEqual({ state: "ready", resolution: sample });
  expect(requests).toEqual([{ method: "GET", path: "/api/v1/resolutions/res_1" }]);
});

test("readResolution reports a coded problem, a network loss, and an empty answer", async () => {
  answer = () => replyProblem(404, "resolution.missing");
  expect(await readResolution("gone")).toEqual({ state: "failed", code: "resolution.missing" });
  answer = () => { throw new TypeError("offline"); };
  expect(await readResolution("res_1")).toEqual({ state: "failed", code: "engine.unreachable" });
  answer = () => new Response(null, { status: 204 });
  expect(await readResolution("res_1")).toEqual({ state: "failed", code: "answer.empty" });
});

test("useResolution polls a running resolution until it finishes and ignores an old id", async () => {
  vi.useFakeTimers();
  const finished = { ...sample, state: "done" as const };
  let count = 0;
  answer = () => replyJson(count++ === 0 ? { ...sample, state: "running" } : finished);
  const view = render(<Reading id="res_1" />);
  await act(async () => { await Promise.resolve(); await Promise.resolve(); });
  expect(screen.getByText("running")).toBeTruthy();
  await act(async () => { await vi.advanceTimersByTimeAsync(1000); });
  expect(screen.getByText("done")).toBeTruthy();
  view.rerender(<Reading id="res_2" />);
  await act(async () => { await Promise.resolve(); await Promise.resolve(); });
  expect(requests.at(-1)?.path).toBe("/api/v1/resolutions/res_2");
});

test("addResolvedFiles sends one add operation with the selected links", async () => {
  answer = async (request) => {
    requests.at(-1)!.body = await request.json();
    return replyJson(operation, 202);
  };
  const links = [{ url: "https://download.blender.org/file.zip", resolution: "res_1" }];
  expect(await submit(links)).toEqual({ state: "accepted", id: "op_1" });
  expect(requests).toEqual([{ method: "POST", path: "/api/v1/operations", body: { action: "add", links } }]);
});

test("addResolvedFiles reports problem, network loss, and empty answers", async () => {
  answer = () => replyProblem(422, "operation.invalid");
  expect(await submit([])).toEqual({ state: "failed", code: "operation.invalid" });
  answer = () => { throw new TypeError("offline"); };
  expect(await submit([])).toEqual({ state: "failed", code: "engine.unreachable" });
  answer = () => new Response(null, { status: 204 });
  expect(await submit([])).toEqual({ state: "failed", code: "answer.empty" });
});

test("startResolution posts the one link and returns the id of the running resolution", async () => {
  answer = async (request) => {
    requests.at(-1)!.body = await request.json();
    return replyJson({ ...sample, state: "running" }, 202);
  };
  expect(await startResolution("https://media.example.test/watch/bunny")).toEqual({ state: "accepted", id: "res_1" });
  expect(requests).toEqual([{ method: "POST", path: "/api/v1/resolutions", body: { links: ["https://media.example.test/watch/bunny"] } }]);
});

test("startResolution reports problem, network loss, and empty answers", async () => {
  answer = () => replyProblem(422, "link.invalid");
  expect(await startResolution("x")).toEqual({ state: "failed", code: "link.invalid" });
  answer = () => { throw new TypeError("offline"); };
  expect(await startResolution("x")).toEqual({ state: "failed", code: "engine.unreachable" });
  answer = () => new Response(null, { status: 204 });
  expect(await startResolution("x")).toEqual({ state: "failed", code: "answer.empty" });
});
