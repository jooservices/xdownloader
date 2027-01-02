/**
 * Sample `chrome` environment for V65 (`popup-downloads.html`): the three running files and the paused one of the design
 * and an engine that answers. `?state=empty`, `?state=loading` and `?state=offline` draw the other pictures of the view.
 */
interface HostRequest {
  type?: string;
  id?: number;
  method?: string;
  path?: string;
  body?: Record<string, unknown>;
}

const MB = 1_000_000;
const STATE = new URLSearchParams(window.location.search).get("state");
const SAMPLE = [
  { id: "dl_0", name: "ubuntu-24.04.3-desktop-amd64.iso", state: "running", desired_state: "running", done: 3_660 * MB, size: 5_900 * MB },
  { id: "dl_1", name: "Big Buck Bunny 2160p 60fps.mp4", state: "running", desired_state: "running", done: 218 * MB, size: 642 * MB },
  { id: "dl_2", name: "blender-5.0.1-windows-x64.msi", state: "running", desired_state: "running", done: 333 * MB, size: 378 * MB },
  { id: "dl_7", name: "Dữ liệu dân số Việt Nam 2019.xlsx", state: "paused", desired_state: "paused", done: 5 * MB, size: 12 * MB },
];

function sampleAnswer(request: HostRequest): unknown {
  const key = `${request.method ?? ""} ${request.path ?? ""}`;
  if (key === "GET /summary") return { bytes_per_sec: 80_100_000, counts: { all: 15, running: 3, queued: 2, paused: 1, completed: 5, attention: 4 } };
  if (key.startsWith("GET /downloads")) return { items: STATE === "empty" ? [] : SAMPLE, next: null, total: SAMPLE.length };
  if (key === "GET /health") return { status: "ok" };
  return {};
}

function openSampleHost(): unknown {
  const handlers: Array<(message: unknown) => void> = [];
  const emit = (message: unknown): void => handlers.forEach((fn) => fn(message));
  return {
    onMessage: { addListener: (fn: (message: unknown) => void): void => void handlers.push(fn) },
    onDisconnect: { addListener: (): void => undefined },
    postMessage: (request: HostRequest): void => {
      if (request.type === "hello") queueMicrotask(() => emit({ type: "hello", version: 1, engine: "sample", port: 17480 }));
      if (request.type !== "call" || STATE === "loading") return;
      if (STATE === "offline") queueMicrotask(() => emit({ type: "fail", id: request.id, code: "engine.not_started" }));
      else queueMicrotask(() => emit({ type: "reply", id: request.id, status: 200, body: sampleAnswer(request) }));
    },
  };
}

const sampleChrome = {
  runtime: { connectNative: openSampleHost, sendMessage: async () => ({ origin: "http://127.0.0.1:17480" }) },
  tabs: { query: async () => [], create: async () => ({ id: 13 }) },
  i18n: { getUILanguage: () => new URLSearchParams(window.location.search).get("lang") ?? navigator.language ?? "vi" },
};

Object.defineProperty(window, "chrome", { configurable: true, value: sampleChrome });
