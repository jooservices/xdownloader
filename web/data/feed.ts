import { ProblemError, api } from "../api-client/index.ts";
import type { Connection, Event, Progress } from "./store.ts";

export type Message =
  | { t: "event"; id: number; event: Event }
  | { t: "progress"; items: Progress[] }
  | { t: "state"; state: Connection }
  | { t: "reload" };
export type Up = { t: "retry" } | { t: "hello" };

export const RECONNECT_MS = 5000;
export const BUILD_VERSION: string | undefined = import.meta.env.VITE_XD_VERSION;
const KINDS = "completed,failed,changed,removed,module";
const STOP = -1;

type Frame = { id: number | undefined; event: string; data: string };

const viaGlobal = (request: Request) => globalThis.fetch(request);

function parseBlock(block: string): Frame | undefined {
  let id: number | undefined;
  let event = "message";
  const data: string[] = [];
  for (const line of block.split("\n")) {
    const at = line.indexOf(":");
    if (at < 0) {
      continue;
    }
    const field = line.slice(0, at);
    const value = line.slice(at + 1).replace(/^ /, "");
    if (field === "id" && /^\d+$/.test(value)) {
      id = Number(value);
    } else if (field === "event") {
      event = value;
    } else if (field === "data") {
      data.push(value);
    }
  }
  return data.length === 0 ? undefined : { id, event, data: data.join("\n") };
}

// Server-sent events arrive in pieces of any size; a frame ends at an empty line.
export function frames(): (chunk: string) => Frame[] {
  let rest = "";
  return (chunk) => {
    const blocks = (rest + chunk).replace(/\r\n/g, "\n").split("\n\n");
    rest = blocks.pop() as string;
    return blocks.flatMap((block) => parseBlock(block) ?? []);
  };
}

function decode(text: string): unknown {
  try {
    return JSON.parse(text);
  } catch {
    return undefined;
  }
}

type FeedOptions = { send: (m: Message) => void; lastId?: number | undefined; version?: string | undefined };

// The one reader of GET /events. It keeps the last event number, so a new connection asks only for what is missing.
export function createFeed(o: FeedOptions) {
  let lastId = o.lastId;
  let state: Connection = "open";
  let running = false;
  let expired = false;
  let wake: (() => void) | undefined;

  function set(next: Connection): void {
    if (next !== state) {
      state = next;
      o.send({ t: "state", state });
    }
  }

  function handle(f: Frame): void {
    const data = decode(f.data);
    if (f.event === "progress" && Array.isArray(data)) {
      o.send({ t: "progress", items: data as Progress[] });
    } else if (f.event === "event" && f.id !== undefined && (lastId === undefined || f.id > lastId) && typeof data === "object" && data !== null) {
      lastId = f.id;
      o.send({ t: "event", id: f.id, event: data as Event });
    }
  }

  async function otherVersion(): Promise<boolean> {
    if (o.version === undefined) {
      return false;
    }
    const reply = await api.GET("/capabilities", { fetch: viaGlobal });
    return reply.data !== undefined && reply.data.version !== o.version;
  }

  async function open(): Promise<ReadableStream<Uint8Array>> {
    const header = lastId === undefined ? {} : { "Last-Event-ID": String(lastId) };
    const reply = await api.GET("/events", { params: { query: { kinds: KINDS }, header }, parseAs: "stream", fetch: viaGlobal });
    if (!reply.data) {
      throw new Error("no stream");
    }
    return reply.data;
  }

  async function read(stream: ReadableStream<Uint8Array>): Promise<void> {
    const reader = stream.getReader();
    const text = new TextDecoder();
    const parse = frames();
    for (let part = await reader.read(); !part.done; part = await reader.read()) {
      parse(text.decode(part.value, { stream: true })).forEach(handle);
    }
  }

  function failed(error: unknown): number {
    if (error instanceof ProblemError && error.status === 401) {
      set("signed_out");
      return STOP;
    }
    if (error instanceof ProblemError && error.status === 410) {
      lastId = undefined;
      expired = true;
      return 0;
    }
    set("engine_stopped");
    return RECONNECT_MS;
  }

  // Returns how long to wait before the next try, or STOP when only a person can help.
  async function attempt(): Promise<number> {
    try {
      if (await otherVersion()) {
        set("other_version");
        return STOP;
      }
      const stream = await open();
      set("open");
      if (expired) {
        expired = false;
        o.send({ t: "reload" });
      }
      await read(stream);
      set("engine_stopped");
      return RECONNECT_MS;
    } catch (error) {
      return failed(error);
    }
  }

  function sleep(ms: number): Promise<void> {
    return new Promise((resolve) => {
      const timer = setTimeout(resolve, ms);
      wake = () => {
        clearTimeout(timer);
        resolve();
      };
    });
  }

  async function run(): Promise<void> {
    running = true;
    for (let wait = await attempt(); wait !== STOP; wait = await attempt()) {
      await sleep(wait);
    }
    running = false;
  }

  return {
    state: () => state,
    start(): void {
      if (!running) {
        void run();
      }
    },
    retry(): void {
      if (running) {
        wake?.();
      } else {
        void run();
      }
    },
  };
}

export type Feed = ReturnType<typeof createFeed>;

type Port = Pick<MessagePort, "postMessage" | "onmessage" | "start">;
export type Scope = { onconnect: ((e: { ports: [Port, ...Port[]] }) => void) | null };

// The body of the shared worker: one feed for every tab that connects.
export function serve(scope: Scope): void {
  const ports = new Set<Port>();
  const feed = createFeed({ send: (m) => ports.forEach((p) => p.postMessage(m)), version: BUILD_VERSION });
  scope.onconnect = ({ ports: [port] }) => {
    ports.add(port);
    port.onmessage = ({ data }) => ((data as Up).t === "retry" ? feed.retry() : port.postMessage({ t: "state", state: feed.state() }));
    port.start();
    feed.start();
  };
}
