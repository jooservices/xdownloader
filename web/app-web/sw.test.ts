import { expect, test, vi } from "vitest";
import { attach, kindOf, SHELL, type Scope, type Store } from "./sw.ts";

const ORIGIN = "https://nas.local";
const at = (path: string, extra: { method?: string; mode?: string } = {}) => ({ method: "GET", mode: "no-cors", ...extra, url: `${ORIGIN}${path}` });

test("only the shell is kept: the page and its files, never the API, never another site, never a write", () => {
  expect(kindOf(at("/downloads", { mode: "navigate" }), ORIGIN)).toBe("page");
  expect(kindOf(at("/assets/index-1.js"), ORIGIN)).toBe("asset");
  expect(kindOf(at("/icon-192.png"), ORIGIN)).toBe("asset");
  expect(kindOf(at("/manifest.webmanifest"), ORIGIN)).toBe("asset");
  expect(kindOf(at("/api/v1/summary"), ORIGIN)).toBeUndefined();
  expect(kindOf(at("/api/v1/events", { mode: "navigate" }), ORIGIN)).toBeUndefined();
  expect(kindOf(at("/other.js"), ORIGIN)).toBeUndefined();
  expect(kindOf({ method: "GET", mode: "no-cors", url: "https://else.example/assets/a.js" }, ORIGIN)).toBeUndefined();
  expect(kindOf(at("/assets/a.js", { method: "POST" }), ORIGIN)).toBeUndefined();
});

function fake() {
  const files = new Map<string, Response>();
  const names = new Set<string>([SHELL, "old"]);
  const key = (r: Request | string) => (typeof r === "string" ? r : new URL(r.url).pathname);
  const cache = {
    match: async (r: Request | string) => files.get(key(r)),
    put: async (r: Request | string, answer: Response) => void files.set(key(r), answer),
  };
  const store = {
    open: async () => cache,
    keys: async () => [...names],
    delete: async (name: string) => names.delete(name),
  } as unknown as Store;
  const listeners = new Map<string, (e: never) => void>();
  const scope = {
    location: { origin: ORIGIN },
    addEventListener: (type: string, fn: (e: never) => void) => void listeners.set(type, fn),
    skipWaiting: vi.fn(async () => undefined),
    clients: { claim: vi.fn(async () => undefined) },
  } as unknown as Scope;
  return { files, names, store, scope, listeners };
}

async function run(listeners: Map<string, (e: never) => void>, type: string, event: object) {
  let work: Promise<unknown> | undefined;
  const e = { ...event, waitUntil: (p: Promise<unknown>) => void (work = p), respondWith: (p: Promise<unknown>) => void (work = p) };
  listeners.get(type)?.(e as never);
  return work;
}

const get = (path: string) => new Request(`${ORIGIN}${path}`);

test("install takes over at once, activate drops the old caches and claims the pages", async () => {
  const { scope, store, listeners, names } = fake();
  attach(scope, store, async () => new Response("x"));
  await run(listeners, "install", {});
  expect(scope.skipWaiting).toHaveBeenCalled();
  await run(listeners, "activate", {});
  expect([...names]).toEqual([SHELL]);
  expect(scope.clients.claim).toHaveBeenCalled();
});

test("a request that is not the shell is left to the browser", async () => {
  const { scope, store, listeners } = fake();
  attach(scope, store, async () => new Response("x"));
  expect(await run(listeners, "fetch", { request: get("/api/v1/summary") })).toBeUndefined();
});

test("a file of the shell comes from the cache after the first time", async () => {
  const { scope, store, listeners, files } = fake();
  const net = vi.fn(async () => new Response("js"));
  attach(scope, store, net);
  const first = (await run(listeners, "fetch", { request: get("/assets/a.js") })) as Response;
  expect(await first.text()).toBe("js");
  expect(files.has("/assets/a.js")).toBe(true);
  const second = (await run(listeners, "fetch", { request: get("/assets/a.js") })) as Response;
  expect(await second.text()).toBe("js");
  expect(net).toHaveBeenCalledTimes(1);
});

test("a failed answer for a file is not kept", async () => {
  const { scope, store, listeners, files } = fake();
  attach(scope, store, async () => new Response("no", { status: 404 }));
  const answer = (await run(listeners, "fetch", { request: get("/assets/a.js") })) as Response;
  expect(answer.status).toBe(404);
  expect(files.size).toBe(0);
});

test("the page comes from the network and is kept; without a network the kept page opens", async () => {
  const { scope, store, listeners, files } = fake();
  let up = true;
  attach(scope, store, async () => {
    if (!up) {
      throw new TypeError("offline");
    }
    return new Response("<html>");
  });
  const request = { url: `${ORIGIN}/downloads`, method: "GET", mode: "navigate" };
  const online = (await run(listeners, "fetch", { request })) as Response;
  expect(await online.text()).toBe("<html>");
  expect(files.has("/")).toBe(true);
  up = false;
  const offline = (await run(listeners, "fetch", { request })) as Response;
  expect(await offline.text()).toBe("<html>");
});

test("a page that was never kept fails when there is no network", async () => {
  const { scope, store, listeners } = fake();
  attach(scope, store, async () => {
    throw new TypeError("offline");
  });
  const request = { url: `${ORIGIN}/downloads`, method: "GET", mode: "navigate" };
  await expect(run(listeners, "fetch", { request })).rejects.toThrow("offline");
});

test("a failed page answer is shown but not kept", async () => {
  const { scope, store, listeners, files } = fake();
  attach(scope, store, async () => new Response("no", { status: 500 }));
  const request = { url: `${ORIGIN}/downloads`, method: "GET", mode: "navigate" };
  const answer = (await run(listeners, "fetch", { request })) as Response;
  expect(answer.status).toBe(500);
  expect(files.size).toBe(0);
});

test("the module attaches itself to the worker scope it runs in", async () => {
  const add = vi.spyOn(self, "addEventListener");
  vi.resetModules();
  await import("./sw.ts");
  expect(add.mock.calls.map((c) => c[0])).toEqual(expect.arrayContaining(["install", "activate", "fetch"]));
  add.mockRestore();
});
