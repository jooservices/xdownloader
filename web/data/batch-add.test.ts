import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { stubRequest } from "./testkit.ts";
import { addBatch, checkLinks, createBatchGroup, probeBatch } from "./batch-add.ts";

stubRequest();

const group = { id: "gr_1", name: "Batch", desired_state: "running", done: 0, size: null, files: 0, failed: 0 } as const;
const operation = { id: "op_1", state: "done", total: 1, results: [{ id: "#0", ok: true, problem: null }], undo_until: null } as const;
const checked = [{ link: "https://example.test/a.zip", alive: true, size: 10, code: null }] as const;
const requests: { method: string; path: string; body?: unknown }[] = [];
let respond: (request: Request) => Response | Promise<Response>;

beforeEach(() => {
  requests.length = 0;
  respond = () => new Response(null, { status: 204 });
  vi.stubGlobal("fetch", async (request: Request) => {
    requests.push({ method: request.method, path: new URL(request.url).pathname, body: request.method === "GET" ? undefined : await request.clone().json() });
    return respond(request);
  });
});

afterEach(() => vi.unstubAllGlobals());

test("creates a named group without ids and adds links through one operation", async () => {
  respond = (request) => new URL(request.url).pathname.endsWith("/groups") ? new Response(JSON.stringify(group), { status: 201 }) : new Response(JSON.stringify(operation), { status: 202 });
  const made = await createBatchGroup("Batch");
  const added = await addBatch([{ url: "https://example.test/a.zip", group: "gr_1" }]);

  expect(made).toEqual({ kind: "created", group });
  expect(added).toEqual({ kind: "accepted", operation });
  expect(requests).toEqual([
    { method: "POST", path: "/api/v1/groups", body: { name: "Batch" } },
    { method: "POST", path: "/api/v1/operations", body: { action: "add", links: [{ url: "https://example.test/a.zip", group: "gr_1" }] } },
  ]);
});

test("checks links through the bounded link-check API", async () => {
  respond = async (request) => new Response(JSON.stringify(((await request.clone().json()) as { links: string[] }).links.map((link) => ({ ...checked[0], link }))), { status: 200 });
  const links = Array.from({ length: 450 }, (_, index) => `https://example.test/${index}.zip`);

  expect(await checkLinks(links)).toEqual({ kind: "checked", links: links.map((link) => ({ ...checked[0], link })) });
  expect(requests.map((request) => ({ ...request, body: (request.body as { links: string[] }).links.length }))).toEqual([
    { method: "POST", path: "/api/v1/link-checks", body: 200 },
    { method: "POST", path: "/api/v1/link-checks", body: 200 },
    { method: "POST", path: "/api/v1/link-checks", body: 50 },
  ]);
  expect(await checkLinks([])).toEqual({ kind: "checked", links: [] });
  expect(requests).toHaveLength(3);
});

test("probes no more than the first 20 links and keeps individual failures", async () => {
  respond = async (request) => (await request.clone().json() as { url: string }).url.endsWith("/p")
    ? new Response(JSON.stringify({ type: "x", status: 502, code: "source.unreachable", values: {}, request_id: "r" }), { status: 502, headers: { "content-type": "application/problem+json" } })
    : new Response(JSON.stringify({ draft: "dr_1", kind: "file", name: "a.zip", size: 10, resumable: true, content_type: null, duplicate_of: null, exists: false, free_bytes: 100 }));
  const links = Array.from({ length: 25 }, (_, index) => `https://example.test/${index === 1 ? "p" : `file-${index}.zip`}`);

  const found = await probeBatch(links);

  expect(found).toHaveLength(20);
  expect(found[0]).toMatchObject({ state: "ready", probe: { draft: "dr_1" } });
  expect(found[1]).toEqual({ url: links[1], state: "failed", code: "source.unreachable" });
  expect(requests.filter((request) => request.path === "/api/v1/probes")).toHaveLength(20);
});

test("returns API problems, unreachable answers, and empty responses as data results", async () => {
  respond = () => new Response(JSON.stringify({ type: "x", status: 403, code: "access.denied", values: {}, request_id: "r" }), { status: 403, headers: { "content-type": "application/problem+json" } });
  expect(await createBatchGroup("Batch")).toEqual({ kind: "failed", code: "access.denied" });
  respond = () => { throw new TypeError("offline"); };
  expect(await addBatch([])).toEqual({ kind: "failed", code: "engine.unreachable" });
  expect(await checkLinks(["https://example.test/a.zip"])).toEqual({ kind: "failed", code: "engine.unreachable" });
  respond = () => new Response(null, { status: 204 });
  expect(await createBatchGroup("Batch")).toEqual({ kind: "failed", code: "answer.empty" });
  expect(await addBatch([])).toEqual({ kind: "failed", code: "answer.empty" });
  expect(await checkLinks(["https://example.test/a.zip"])).toEqual({ kind: "failed", code: "answer.empty" });
  expect(await probeBatch(["https://example.test/a.zip"])).toEqual([{ url: "https://example.test/a.zip", state: "failed", code: "answer.empty" }]);
});
