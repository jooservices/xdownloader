import { vi } from "vitest";
import { replyJson, replyProblem } from "./testkit.ts";
import type { Download } from "./store.ts";
import type { Queue } from "./lists.ts";

export type Sent = { method: string; path: string; ifMatch: string | null; body: unknown };

export const queue = (id: string, extra: Partial<Queue> = {}): Queue => ({
  id,
  name: id === "main" ? "Chính" : id,
  files_at_once: 3,
  per_site: 2,
  bytes_per_sec: null,
  paused: false,
  waiting: 0,
  revision: 1,
  ...extra,
});

export const waitingFile = (id: string, name: string, priority: -1 | 0 | 1 = 0): Download =>
  ({ id, name, revision: 1, state: "queued", plan: { connections: null, bytes_per_sec: null, queue: "main", priority } }) as Download;

function readBody(request: Request): Promise<unknown> {
  return request.method === "GET" || request.method === "DELETE" ? Promise.resolve(undefined) : request.json();
}

/** A stand-in for the queue routes of the engine: it keeps queues and the waiting order of their files, and writes down what it was sent. */
export function startQueueEngine(queues: Queue[], waiting: Record<string, Download[]> = {}) {
  const sent: Sent[] = [];
  const refusals: number[] = [];
  const held = queues.map((one) => ({ ...one }));

  function bump(id: string, change: Partial<Queue>): Queue {
    const at = held.findIndex((one) => one.id === id);
    held[at] = { ...held[at]!, ...change, revision: held[at]!.revision + 1 };
    return held[at]!;
  }

  function reorder(id: string, ids: string[]): Response {
    const files = waiting[id] ?? [];
    waiting[id] = ids.map((one) => files.find((file) => file.id === one)!);
    return replyJson(bump(id, {}));
  }

  function write(request: Request, path: string, body: unknown): Response {
    const order = /^\/api\/v1\/queues\/([^/]+)\/order$/.exec(path)?.[1];
    const one = /^\/api\/v1\/queues\/([^/]+)$/.exec(path)?.[1];
    if (order !== undefined) {
      return reorder(order, (body as { ids: string[] }).ids);
    }
    if (request.method === "POST") {
      const made = { ...(body as Partial<Queue>), id: `q_${held.length}`, waiting: 0, revision: 1 } as Queue;
      held.push(made);
      return replyJson(made, 201);
    }
    if (request.method === "DELETE") {
      held.splice(held.findIndex((q) => q.id === one), 1);
      return new Response(null, { status: 204 });
    }
    return one === undefined ? replyProblem(404) : replyJson(bump(one, body as Partial<Queue>));
  }

  function read(url: URL): Response | undefined {
    if (url.pathname === "/api/v1/queues") {
      return replyJson(held);
    }
    if (url.pathname !== "/api/v1/downloads") {
      return undefined;
    }
    const of = /queue:([^,]+)/.exec(url.searchParams.get("filter") ?? "")?.[1] ?? "main";
    return replyJson({ items: waiting[of] ?? [], next: null, total: (waiting[of] ?? []).length });
  }

  async function route(request: Request): Promise<Response> {
    const url = new URL(request.url);
    const body = await readBody(request);
    sent.push({ method: request.method, path: url.pathname + url.search, ifMatch: request.headers.get("if-match"), body });
    const refused = request.method === "GET" ? undefined : refusals.shift();
    if (refused !== undefined) {
      return replyProblem(refused, refused === 412 ? "revision.old" : "queue.invalid");
    }
    if (request.method === "GET") {
      return read(url) ?? replyProblem(404);
    }
    if (url.pathname.startsWith("/api/v1/downloads/")) {
      return replyJson({ ...(waiting.main?.[0] ?? {}), ...(body as object) });
    }
    return write(request, url.pathname, body);
  }

  vi.stubGlobal("fetch", (request: Request) => route(request));
  return { sent, refusals, queues: held, waiting };
}
