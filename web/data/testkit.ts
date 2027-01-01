import { vi } from "vitest";
import type { components } from "../api-client/schema.ts";
import type { Download, Progress } from "./store.ts";

type FileEntry = components["schemas"]["FileEntry"];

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

export type Body = Record<string, unknown>;
export type Reply = Response | Promise<Response>;
export const replyJson = (body: unknown, status = 200): Response =>
  new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });
export const replyProblem = (status: number, code = `test.${status}`, values: Record<string, string> = {}): Response =>
  new Response(JSON.stringify({ type: "x", status, code, values, request_id: "r" }), {
    status,
    headers: { "content-type": "application/problem+json" },
  });

export function probe(extra: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    draft: "dr_1",
    kind: "file",
    name: "file.iso",
    size: 1_000_000,
    resumable: true,
    content_type: null,
    duplicate_of: null,
    exists: false,
    free_bytes: 2_000_000,
    ...extra,
  };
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

// What the engine answers to an operation by ids: every item done, and eight seconds to undo it.
export function operation(body: Body, extra: Record<string, unknown> = {}): Record<string, unknown> {
  const ids = (body.ids as string[] | undefined) ?? [];
  return {
    id: "op_1",
    state: "done",
    total: ids.length,
    results: ids.map((id) => ({ id, ok: true, problem: null })),
    undo_until: new Date(Date.now() + 8000).toISOString(),
    ...extra,
  };
}

function problem(status: number): Response {
  const body = { type: "x", status, code: `test.${status}`, values: {}, request_id: "r" };
  return new Response(JSON.stringify(body), { status, headers: { "content-type": "application/problem+json" } });
}

// api-kit etag.rs: If-Match is a revision only when it is a quoted whole number. Anything else is no revision.
function readRevision(header: string | null): number | undefined {
  if (header === null || !/^"\d+"$/.test(header)) {
    return undefined;
  }
  return Number(header.slice(1, -1));
}

type ModuleSettings = { id: string; value: Record<string, unknown>; revision: number };
type SettingPatch = { id: string; ifMatch: string | null; body: Record<string, unknown>; status: number };

function moduleRow(id: string): { id: string; name: string; enabled: boolean; state: string; needs: string[]; failure: null } {
  return { id, name: id, enabled: true, state: "running", needs: [], failure: null };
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
  const patches: { id: string; ifMatch: string | null; body: Record<string, unknown> }[] = [];
  const patchAnswers: Answer[] = [];
  const lists: Record<string, unknown> = { lanes: [], credentials: [], queues: [], roots: [] };
  const text = new TextEncoder();
  const probes: Body[] = [];
  const created: { key: string | null; body: Body }[] = [];
  const openings: { id: string; body: Body }[] = [];
  const openingAnswers: Answer[] = [];
  const contents: string[] = [];
  const contentAnswers: Answer[] = [];
  const files = new Map<string, FileEntry[]>();
  const filePatches: { id: string; body: Record<string, unknown> }[] = [];
  const fileAnswers: Answer[] = [];
  const operations: Body[] = [];
  const groups: Body[] = [];
  const linkChecks: Body[] = [];
  const resolves: Body[] = [];
  const resolutions = new Map<string, unknown>();
  const reversals: string[] = [];
  // The log of a download, page by page; a download without one answers 404.
  const logs = new Map<string, unknown[][]>();
  // Module settings keep a revision. A quoted If-Match that is not that revision is 412, as the settings route does.
  // A missing header is no revision (etag.rs) and the change is applied; downloads are stricter and answer 428.
  const moduleSettings = new Map<string, ModuleSettings>();
  const settingPatches: SettingPatch[] = [];
  let onProbe: (body: Body) => Reply = () => replyJson(probe());
  let onCreate: (body: Body) => Reply = (body) => replyJson(download("new", 1, { name: String(body.url) }), 201);
  let onOperate: (body: Body) => Reply = (body) => replyJson(operation(body), 202);
  let onGroup: (body: Body) => Reply = (body) => replyJson({ id: "gr_1", name: String(body.name), desired_state: "running", done: 0, size: null, files: 0, failed: 0 }, 201);
  let onResolve: (body: Body) => Reply = () => problem(404);
  let onCheckLinks: (body: Body) => Reply = (body) => replyJson(((body.links as string[] | undefined) ?? []).map((link) => ({ link, alive: null, size: null, code: null })));
  let onReverse: (id: string) => Reply = (id) => replyJson(operation({ ids: [id] }), 202);
  let onList: ((url: URL) => Response) | undefined;
  let onFilesRead: ((id: string) => Reply) | undefined;
  let onFilesWrite: ((id: string, body: Record<string, unknown>) => Reply) | undefined;
  let version = "1.0.0";
  let capabilities: string[] = [];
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
    if (onList !== undefined) {
      return onList(url);
    }
    const at = Number(url.searchParams.get("cursor") ?? 0);
    const next = at + 1 < pages.length ? String(at + 1) : null;
    return json({ items: pages[at] ?? [], next, total: 0 });
  }

  function patch(id: string, ifMatch: string | null, body: Record<string, unknown>): Response {
    patches.push({ id, ifMatch, body });
    // Stand-in for the engine: If-Match must be a quoted integer, or the change is 428 revision.missing.
    // The body is not applied, and a scripted answer stays queued for a later quoted request.
    if (ifMatch === null || !/^"\d+"$/.test(ifMatch)) {
      return replyProblem(428, "revision.missing");
    }
    const answer = patchAnswers.shift();
    if (answer === "down") {
      throw new TypeError("no answer");
    }
    if (typeof answer === "number") {
      return answer === 204 ? new Response(null, { status: 204 }) : problem(answer);
    }
    const found = downloads.get(id) as Download;
    const next = { ...found, ...body, revision: found.revision + 1 } as Download;
    downloads.set(id, next);
    return json(next);
  }

  function content(id: string): Response {
    contents.push(id);
    const answer = contentAnswers.shift();
    if (answer === "down") {
      throw new TypeError("no answer");
    }
    return typeof answer === "number" ? problem(answer) : new Response("bytes", { status: 200, headers: { "content-type": "application/octet-stream" } });
  }

  async function readFiles(id: string): Promise<Response> {
    const scripted = fileAnswers.shift();
    if (scripted === "down") throw new TypeError("no answer");
    if (typeof scripted === "number") return replyProblem(scripted, scripted === 422 ? "zip.damaged" : `test.${scripted}`);
    if (onFilesRead !== undefined) return await onFilesRead(id);
    const held = files.get(id);
    return held === undefined ? replyProblem(404, "file.missing") : json(held);
  }

  async function writeFiles(id: string, request: Request): Promise<Response> {
    const body = (await request.json()) as Record<string, unknown>;
    filePatches.push({ id, body });
    if (onFilesWrite !== undefined) return await onFilesWrite(id, body);
    const scripted = fileAnswers.shift();
    if (scripted === "down") throw new TypeError("no answer");
    if (typeof scripted === "number") return replyProblem(scripted, scripted === 409 ? "files.fixed" : `test.${scripted}`);
    const held = files.get(id);
    if (held === undefined) return replyProblem(404, "file.missing");
    const paths = body.paths as string[];
    const selected = body.selected as boolean;
    const next = held.map((entry) => (paths.includes(entry.path) ? { ...entry, selected } : entry));
    files.set(id, next);
    return json(next);
  }

  function log(url: URL, id: string): Response {
    const held = logs.get(id);
    if (held === undefined) {
      return problem(404);
    }
    const at = Number(url.searchParams.get("cursor") ?? 0);
    return json({ items: held[at] ?? [], next: at + 1 < held.length ? String(at + 1) : null });
  }

  function meta(url: URL): Response | undefined {
    const logged = /^\/api\/v1\/downloads\/(.+)\/log$/.exec(url.pathname)?.[1];
    if (logged !== undefined) {
      return log(url, logged);
    }
    const file = /^\/api\/v1\/downloads\/(.+)\/content$/.exec(url.pathname)?.[1];
    if (file !== undefined) {
      return content(file);
    }
    if (url.pathname === "/api/v1/events") {
      return events();
    }
    if (url.pathname === "/api/v1/capabilities") {
      return capabilitiesStatus === 200 ? json({ version, capabilities }) : problem(capabilitiesStatus);
    }
    return undefined;
  }

  function read(url: URL, one: string | undefined): Response {
    const named = /^\/api\/v1\/(lanes|credentials|queues|storage\/roots)$/.exec(url.pathname)?.[1]?.replace("storage/", "");
    const resolutionId = /^\/api\/v1\/resolutions\/(.+)$/.exec(url.pathname)?.[1];
    if (resolutionId !== undefined) {
      const foundResolution = resolutions.get(resolutionId);
      return foundResolution === undefined ? problem(404) : json(foundResolution);
    }
    if (url.pathname === "/api/v1/downloads") {
      return list(url);
    }
    if (named !== undefined) {
      return json(lists[named]);
    }
    const found = one === undefined ? undefined : downloads.get(one);
    return found === undefined ? problem(404) : json(found);
  }

  function opened(answer: Answer | undefined): Response {
    if (answer === "down") {
      throw new TypeError("no answer");
    }
    return typeof answer === "number" ? problem(answer) : new Response(null, { status: 204 });
  }

  async function post(url: URL, request: Request): Promise<Response> {
    const reversal = /^\/api\/v1\/operations\/(.+)\/reversals$/.exec(url.pathname)?.[1];
    if (reversal !== undefined) {
      reversals.push(reversal);
      return onReverse(reversal);
    }
    const body = (await request.json()) as Body;
    if (url.pathname === "/api/v1/probes") {
      probes.push(body);
      return onProbe(body);
    }
    if (url.pathname === "/api/v1/operations") {
      operations.push(body);
      return onOperate(body);
    }
    if (url.pathname === "/api/v1/groups") {
      groups.push(body);
      return onGroup(body);
    }
    if (url.pathname === "/api/v1/resolutions") {
      resolves.push(body);
      return onResolve(body);
    }
    if (url.pathname === "/api/v1/link-checks") {
      linkChecks.push(body);
      return onCheckLinks(body);
    }
    const opening = /^\/api\/v1\/downloads\/(.+)\/openings$/.exec(url.pathname)?.[1];
    if (opening !== undefined) {
      openings.push({ id: opening, body });
      return opened(openingAnswers.shift());
    }
    created.push({ key: request.headers.get("idempotency-key"), body });
    return onCreate(body);
  }

  function moduleRead(held: ModuleSettings): Response {
    const reply = json({ schema: {}, value: held.value });
    reply.headers.set("ETag", `"${held.revision}"`);
    return reply;
  }

  async function moduleWrite(held: ModuleSettings, request: Request): Promise<Response> {
    const ifMatch = request.headers.get("if-match");
    const body = (await request.json()) as Record<string, unknown>;
    const read = readRevision(ifMatch);
    const stale = read !== undefined && read !== held.revision;
    settingPatches.push({ id: held.id, ifMatch, body, status: stale ? 412 : 200 });
    if (stale) {
      return replyProblem(412, "revision.old");
    }
    held.value = { ...held.value, ...body };
    held.revision += 1;
    return json({ value: held.value });
  }

  async function moduleRoute(request: Request, url: URL): Promise<Response | undefined> {
    if (request.method === "GET" && url.pathname === "/api/v1/modules" && moduleSettings.size > 0) {
      return json([...moduleSettings.keys()].map(moduleRow));
    }
    const id = /^\/api\/v1\/modules\/([^/]+)\/settings$/.exec(url.pathname)?.[1];
    const held = id === undefined ? undefined : moduleSettings.get(id);
    if (held === undefined) {
      return undefined;
    }
    if (request.method === "GET") {
      return moduleRead(held);
    }
    return request.method === "PATCH" ? moduleWrite(held, request) : undefined;
  }

  async function route(request: Request): Promise<Response> {
    const url = new URL(request.url);
    calls.push({ path: url.pathname, lastId: request.headers.get("last-event-id"), query: url.search });
    const fromModule = await moduleRoute(request, url);
    if (fromModule !== undefined) {
      return fromModule;
    }
    const archive = /^\/api\/v1\/downloads\/(.+)\/files$/.exec(url.pathname)?.[1];
    if (archive !== undefined) {
      return request.method === "PATCH" ? writeFiles(archive, request) : readFiles(archive);
    }
    const one = /^\/api\/v1\/downloads\/(.+)$/.exec(url.pathname)?.[1];
    if (request.method === "PATCH" && one !== undefined) {
      return patch(one, request.headers.get("if-match"), (await request.json()) as Record<string, unknown>);
    }
    if (request.method === "POST") {
      return post(url, request);
    }
    return meta(url) ?? read(url, one);
  }

  vi.stubGlobal("fetch", (request: Request) => route(request));

  return {
    calls,
    patches,
    patchAnswers,
    lists,
    downloads,
    pages,
    probes,
    created,
    openings,
    openingAnswers,
    contents,
    contentAnswers,
    files,
    filePatches,
    fileAnswers,
    operations,
    groups,
    linkChecks,
    resolves,
    resolutions,
    reversals,
    logs,
    settingPatches,
    setModule(id: string, value: Record<string, unknown>, revision = 1) {
      moduleSettings.set(id, { id, value: { ...value }, revision });
    },
    operating: (fn: (body: Body) => Reply) => void (onOperate = fn),
    grouping: (fn: (body: Body) => Reply) => void (onGroup = fn),
    resolving: (fn: (body: Body) => Reply) => void (onResolve = fn),
    checking: (fn: (body: Body) => Reply) => void (onCheckLinks = fn),
    reversing: (fn: (id: string) => Reply) => void (onReverse = fn),
    probing: (fn: (body: Body) => Reply) => void (onProbe = fn),
    creating: (fn: (body: Body) => Reply) => void (onCreate = fn),
    listing: (fn: (url: URL) => Response) => void (onList = fn),
    readingFiles: (fn: (id: string) => Reply) => void (onFilesRead = fn),
    writingFiles: (fn: (id: string, body: Record<string, unknown>) => Reply) => void (onFilesWrite = fn),
    script: (...next: Answer[]) => void answers.push(...next),
    setCapabilityList: (list: string[]) => void (capabilities = list),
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
