import { PAGE_QUERY } from "../capture/menus.ts";
import { TAB_MEDIA_QUERY } from "../media/tabs.ts";

/**
 * Sample `chrome` environment for V66 (`popup-media.html`) matching the approved design data:
 * three detected media entries on media.xiph.org, 48 images, and an online engine with `media.streams`.
 */
interface HostRequest {
  type?: string;
  id?: number;
  method?: string;
  path?: string;
  body?: Record<string, unknown>;
}

const SAMPLE_MEDIA = [
  { kind: "file", url: "https://media.xiph.org/tearsofsteel/tears_of_steel_1080p.mov", title: "Tears of Steel", height: 1080, size: 738_000_000, protected: false },
  { kind: "file", url: "https://media.xiph.org/tearsofsteel/tears_of_steel_trailer_720p.mov", title: "Tears of Steel, trailer", height: 720, size: 41_000_000, protected: false },
  { kind: "file", url: "https://media.xiph.org/tearsofsteel/score.flac", title: "score.flac", size: 212_000_000, protected: false, audio: true },
];

const SAMPLE_IMAGES = Array.from({ length: 48 }, (_, index) => ({
  url: `https://media.xiph.org/tearsofsteel/stills/still-${String(index + 1).padStart(2, "0")}.jpg`,
}));

let currentPolicy: Record<string, unknown> = {
  enabled: true,
  types: ["zip", "mp4", "flac"],
  min_bytes: 512_000,
  skip_sites: [],
  hidden_button_sites: [],
  bypass_key: "alt",
  private_windows: false,
  take_inline: false,
  clipboard: false,
  update_rules: false,
  site_rules: [],
  revision: 3,
};

function sampleAnswer(request: HostRequest): unknown {
  const key = `${request.method ?? ""} ${request.path ?? ""}`;
  if (key === "GET /capture-policy") return currentPolicy;
  if (key === "GET /capabilities") return { version: "0.1.0", api: "v1", modules: ["capture", "media"], capabilities: ["system.open", "media.streams"], conflicts: [], local: true };
  if (key === "GET /health") return { status: "ok" };
  if (key === "PATCH /capture-policy") {
    currentPolicy = { ...currentPolicy, ...request.body, revision: Number(currentPolicy.revision) + 1 };
    return currentPolicy;
  }
  if (key === "POST /captures") return { id: "cap_sample", state: "waiting", download_id: "dl_sample", reason: null };
  if (key === "POST /resolutions") return { id: "res_sample", state: "running", title: "Tears of Steel", items: [], failure: null };
  if (key === "POST /link-checks") return [];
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
      if (request.type === "call") queueMicrotask(() => emit({ type: "reply", id: request.id, status: 200, body: sampleAnswer(request) }));
    },
  };
}

const mediaSampleChrome = {
  runtime: {
    connectNative: openSampleHost,
    sendMessage: async (message: { type?: string }) => {
      if (message?.type === TAB_MEDIA_QUERY) return { media: SAMPLE_MEDIA };
      return { origin: "http://127.0.0.1:17480" };
    },
  },
  tabs: {
    query: async () => [{ id: 12, url: "https://media.xiph.org/tearsofsteel/", incognito: false }],
    create: async () => ({ id: 13 }),
    sendMessage: async (_tabId: number, query: { type?: string; what?: string }) => {
      if (query?.type === PAGE_QUERY && query.what === "images") return { images: SAMPLE_IMAGES, title: "Tears of Steel" };
      if (query?.type === PAGE_QUERY && query.what === "media") return { media: [] };
      return { html: "<!doctype html><html><body></body></html>" };
    },
  },
  permissions: {
    contains: async () => true,
    request: async () => true,
  },
  i18n: {
    getUILanguage: () => new URLSearchParams(window.location.search).get("lang") ?? navigator.language ?? "vi",
  },
};

Object.defineProperty(window, "chrome", { configurable: true, value: mediaSampleChrome });
