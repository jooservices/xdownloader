import { vi } from "vitest";
import type { Download, Progress } from "./store.ts";

export type Answer = "stream" | "down" | number;
export type Call = { path: string; lastId: string | null; query: string };

const Plain = Request;

// openapi-fetch keeps the Request class it finds when it is imported, so the setup file runs this first.
// Node needs a full address; this makes /api/v1/... resolve against a test host.
export function stubRequest(): void {
  vi.stubGlobal(
    "Request",
    class extends Plain {
      constructor(input: RequestInfo | URL, init?: RequestInit) {
        super(typeof input === "string" ? new URL(input, "http://engine.test") : input, init);
      }
    },
  );
}

export function download(id: string, revision = 1, extra: Partial<Download> = {}): Download {
  return { id, revision, name: `file-${id}`, state: "running", ...extra } as Download;
}

export function progress(id: string, done: number): Progress {
  return { id, done, size: 100, bytes_per_sec: 10, left_seconds: 1 };
}

export function frame(id: number | undefined, event: string, data: unknown): string {
  return `${id === undefined ? "" : `id: ${id}\n`}event: ${event}\ndata: ${JSON.stringify(data)}\n\n`;
}

function problem(status: number): Response {
  const body = { type: "x", status, code: `test.${status}`, values: {}, request_id: "r" };
  return new Response(JSON.stringify(body), { status, headers: { "content-type": "application/problem+json" } });
}

function json(body: unknown): Response {
  return new Response(JSON.stringify(body), { status: 200, headers: { "content-type": "application/json" } });
}

// A fake engine behind global fetch: it counts calls and lets a test write to the open event stream.
export function startEngine() {
  const calls: Call[] = [];
  const answers: Answer[] = [];
  const downloads = new Map<string, Download>();
  const pages: Download[][] = [];
  const text = new TextEncoder();
  let version = "1.0.0";
  let capabilitiesStatus = 200;
  let open: ReadableStreamDefaultController<Uint8Array> | undefined;

  function events(): Response {
    const answer = answers.shift() ?? "stream";
    if (answer === "down") {
      throw new TypeError("no answer");
    }
    if (typeof answer === "number") {
      return problem(answer);
    }
    const body = new ReadableStream<Uint8Array>({ start: (c) => void (open = c) });
    return new Response(body, { status: 200, headers: { "content-type": "text/event-stream" } });
  }

  function list(url: URL): Response {
    const at = Number(url.searchParams.get("cursor") ?? 0);
    const next = at + 1 < pages.length ? String(at + 1) : null;
    return json({ items: pages[at] ?? [], next, total: 0 });
  }

  function route(request: Request): Response {
    const url = new URL(request.url);
    calls.push({ path: url.pathname, lastId: request.headers.get("last-event-id"), query: url.search });
    const one = /^\/api\/v1\/downloads\/(.+)$/.exec(url.pathname)?.[1];
    if (url.pathname === "/api/v1/events") {
      return events();
    }
    if (url.pathname === "/api/v1/capabilities") {
      return capabilitiesStatus === 200 ? json({ version }) : problem(capabilitiesStatus);
    }
    if (url.pathname === "/api/v1/downloads") {
      return list(url);
    }
    const found = one === undefined ? undefined : downloads.get(one);
    return found === undefined ? problem(404) : json(found);
  }

  vi.stubGlobal("fetch", async (request: Request) => route(request));

  return {
    calls,
    downloads,
    pages,
    script: (...next: Answer[]) => void answers.push(...next),
    setVersion: (v: string) => void (version = v),
    setCapabilities: (status: number) => void (capabilitiesStatus = status),
    emit: (chunk: string) => open?.enqueue(text.encode(chunk)),
    cut: () => {
      open?.close();
      open = undefined;
    },
    opened: () => calls.filter((c) => c.path === "/api/v1/events"),
  };
}
