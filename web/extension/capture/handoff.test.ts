import { createHash } from "node:crypto";
import { existsSync } from "node:fs";
import { mkdtemp, readdir, readFile, rm, unlink, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { PROTOCOL_VERSION, type HostPort } from "../bridge/port.ts";
import type { Browser } from "../browsers/index.ts";
import {
  DATA_LIMIT_MS,
  POLL_INTERVAL_MS,
  START_LIMIT_MS,
  handle,
  next,
  resumePending,
  type HandoffEntry,
  type HandoffPolicy,
  type Signal,
  type State,
} from "./handoff.ts";
import type { Capture } from "./offer.ts";
import { DEFAULT_POLICY, type CaptureMiss } from "./policy.ts";

type Handler<A extends unknown[]> = (...args: A) => void;
type DownloadState = "in_progress" | "interrupted" | "complete";
type HttpAnswer = { status: number; body: unknown };

class FakePort implements HostPort {
  sent: unknown[] = [];
  private messages: Handler<[unknown]>[] = [];
  private closes: Handler<[]>[] = [];
  onMessage = { addListener: (callback: Handler<[unknown]>) => void this.messages.push(callback) };
  onDisconnect = { addListener: (callback: Handler<[]>) => void this.closes.push(callback) };
  constructor(private readonly onSend: (message: unknown, port: FakePort) => void) {}
  postMessage(message: unknown): void {
    this.sent.push(message);
    this.onSend(message, this);
  }
  say(message: unknown): void {
    for (const callback of this.messages) callback(message);
  }
  close(): void {
    for (const callback of this.closes) callback();
  }
}

interface SessionMock {
  data: Record<string, unknown>;
  get: ReturnType<typeof vi.fn>;
  set: ReturnType<typeof vi.fn>;
}

function createSessionMock(
  initial: Record<string, unknown> = {},
  proxyValue: unknown = { mode: "direct" },
  proxyLevel = "controllable_by_this_extension",
  proxyPermission = true,
): SessionMock {
  const data: Record<string, unknown> = { ...initial };
  const get = vi.fn(async (keys: string | string[] | null) => {
    if (keys === null) return { ...data };
    const list = Array.isArray(keys) ? keys : [keys];
    return Object.fromEntries(list.filter((k) => k in data).map((k) => [k, data[k]]));
  });
  const set = vi.fn(async (items: Record<string, unknown>) => {
    Object.assign(data, items);
  });
  vi.stubGlobal("chrome", { ...proxyApi(proxyValue, proxyLevel, proxyPermission), storage: { session: { get, set } } });
  return { data, get, set };
}

function proxyApi(
  value: unknown = { mode: "direct" },
  levelOfControl = "controllable_by_this_extension",
  proxyPermission = true,
) {
  return {
    permissions: {
      contains: vi.fn(async (details: { permissions?: string[] }) =>
        details.permissions?.includes("proxy") === true && proxyPermission,
      ),
    },
    proxy: {
      settings: {
        get: vi.fn(async () => ({ levelOfControl, value })),
      },
    },
  };
}

function sha256(bytes: Uint8Array): string {
  return createHash("sha256").update(bytes).digest("hex");
}

function sampleZip(size: number): Uint8Array {
  const bytes = new Uint8Array(size);
  bytes.set([0x50, 0x4b, 0x03, 0x04]);
  for (let i = 4; i < size; i += 4096) bytes[i] = (i >>> 12) & 0xff;
  return bytes;
}

async function waitForTimer(): Promise<void> {
  while (vi.getTimerCount() === 0) {
    await new Promise<void>((resolve) => setImmediate(resolve));
  }
}

interface FakeEngineOptions {
  helloEngine?: string;
  onPost?: (body: unknown, headers: [string, string][]) => HttpAnswer | null;
  onGet?: (id: string, count: number) => HttpAnswer;
  onDelete?: (id: string) => HttpAnswer;
  disconnectOnHello?: boolean;
}

interface CallLog {
  method: string;
  path: string;
  headers: [string, string][];
  body: unknown;
}

function defaultCapture(id: string): Capture {
  return { id, state: "waiting", download_id: "dl_1", reason: null };
}

function routeCaptureCall(
  call: CallLog,
  options: FakeEngineOptions,
  getCounts: Map<string, number>,
): HttpAnswer {
  if (call.method === "POST" && call.path === "/captures") {
    return options.onPost?.(call.body, call.headers) ?? { status: 201, body: defaultCapture("cap_1") };
  }
  const id = decodeURIComponent(call.path.slice("/captures/".length));
  if (call.method === "GET") {
    const count = (getCounts.get(id) ?? 0) + 1;
    getCounts.set(id, count);
    return options.onGet ? options.onGet(id, count) : { status: 200, body: defaultCapture(id) };
  }
  if (call.method === "DELETE") {
    return options.onDelete ? options.onDelete(id) : { status: 204, body: null };
  }
  return { status: 404, body: { code: "capture.missing" } };
}

function createFakeHost(options: FakeEngineOptions = {}) {
  const calls: CallLog[] = [];
  const getCounts = new Map<string, number>();
  const ports: FakePort[] = [];

  function handleHello(port: FakePort): void {
    if (options.disconnectOnHello) {
      queueMicrotask(() => port.close());
    } else if (options.helloEngine !== undefined) {
      const engine = options.helloEngine;
      queueMicrotask(() => port.say({ type: "hello", version: PROTOCOL_VERSION, engine }));
    }
  }

  function handleMessage(raw: unknown, port: FakePort): void {
    const message = raw as
      | { type: "hello"; version: number }
      | { type: "call"; id: number; method: string; path: string; headers: [string, string][]; body: unknown };
    if (message.type === "hello") {
      handleHello(port);
      return;
    }
    const call: CallLog = {
      method: message.method,
      path: message.path,
      headers: message.headers,
      body: message.body,
    };
    calls.push(call);
    queueMicrotask(() => {
      const answer = routeCaptureCall(call, options, getCounts);
      port.say({ type: "reply", id: message.id, status: answer.status, body: answer.body });
    });
  }

  function connectHost(): chrome.runtime.Port {
    const port = new FakePort(handleMessage);
    ports.push(port);
    return port as unknown as chrome.runtime.Port;
  }

  return { calls, ports, connectHost };
}

interface FakeBrowserOptions {
  connectHost: () => chrome.runtime.Port;
  initialState?: DownloadState;
  browserFile?: { path: string; payload: Uint8Array };
}

function createFakeBrowser(options: FakeBrowserOptions) {
  const listeners = new Set<(delta: chrome.downloads.DownloadDelta) => void>();
  const states = new Map<number, DownloadState>();
  const defaultState: DownloadState = options.initialState ?? "in_progress";

  const downloads = {
    pause: vi.fn(async () => undefined),
    resume: vi.fn(async (id: number) => {
      if (options.browserFile !== undefined) {
        await writeFile(options.browserFile.path, options.browserFile.payload);
      }
      states.set(id, "complete");
    }),
    cancel: vi.fn(async (id: number) => {
      states.set(id, "interrupted");
    }),
    removeFile: vi.fn(async () => {
      if (options.browserFile !== undefined && existsSync(options.browserFile.path)) {
        await unlink(options.browserFile.path);
      }
    }),
    erase: vi.fn(async (query: chrome.downloads.DownloadQuery) => (query.id === undefined ? [] : [query.id])),
    search: vi.fn(async (query: chrome.downloads.DownloadQuery) => {
      const id = query.id ?? 1;
      return [{ id, state: states.get(id) ?? defaultState } as chrome.downloads.DownloadItem];
    }),
    onCreated: { addListener: vi.fn(), removeListener: vi.fn() },
    onChanged: {
      addListener: vi.fn((cb: (delta: chrome.downloads.DownloadDelta) => void) => void listeners.add(cb)),
      removeListener: vi.fn((cb: (delta: chrome.downloads.DownloadDelta) => void) => void listeners.delete(cb)),
    },
  };

  const browser: Browser = {
    name: "chrome",
    canStopRequests: false,
    downloads: downloads as unknown as typeof chrome.downloads,
    menus: {} as typeof chrome.contextMenus,
    connectHost: options.connectHost,
  };

  function emitChange(delta: chrome.downloads.DownloadDelta): void {
    if (delta.state?.current !== undefined) states.set(delta.id, delta.state.current as DownloadState);
    for (const listener of listeners) listener(delta);
  }

  return { browser, downloads, emitChange, listeners };
}

function downloadItem(overrides: Partial<chrome.downloads.DownloadItem> = {}): chrome.downloads.DownloadItem {
  return {
    id: 7,
    url: "https://files.example.test/archive.zip",
    finalUrl: "https://files.example.test/archive.zip",
    referrer: "https://files.example.test/page",
    filename: "/downloads/archive.zip",
    fileSize: 5_000_000,
    incognito: false,
    state: "in_progress",
    ...overrides,
  } as chrome.downloads.DownloadItem;
}

describe("next() pure state transitions", () => {
  const table: [State, Signal, State][] = [
    ["seen", "accepted", "offered"],
    ["seen", "receiving", "seen"],
    ["seen", "refused", "returned"],
    ["seen", "timeout", "returned"],
    ["seen", "browser_done", "returned"],
    ["offered", "accepted", "offered"],
    ["offered", "receiving", "confirmed"],
    ["offered", "refused", "returned"],
    ["offered", "timeout", "returned"],
    ["offered", "browser_done", "returned"],
    ["confirmed", "accepted", "confirmed"],
    ["confirmed", "receiving", "confirmed"],
    ["confirmed", "refused", "confirmed"],
    ["confirmed", "timeout", "confirmed"],
    ["confirmed", "browser_done", "confirmed"],
    ["returned", "accepted", "returned"],
    ["returned", "receiving", "returned"],
    ["returned", "refused", "returned"],
    ["returned", "timeout", "returned"],
    ["returned", "browser_done", "returned"],
  ];

  it.each(table)("next(%s, %s) -> %s", (state, signal, expected) => {
    expect(next(state, signal)).toBe(expected);
  });
});

describe("handoff integration and edge cases", () => {
  beforeEach(() => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "Date"] });
    vi.setSystemTime(new Date("2026-12-26T00:00:00.000Z"));
  });

  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  it("AC1 integration: 5 MB ZIP is cancelled only after GET says receiving, leaving one engine file with matching SHA-256", async () => {
    const dir = await mkdtemp(join(tmpdir(), "xdwl-254-ac1-"));
    try {
      const payload = sampleZip(5_000_000);
      const expectedHash = sha256(payload);
      const browserPath = join(dir, "browser-archive.zip.crdownload");
      const enginePath = join(dir, "archive.zip");
      await writeFile(browserPath, payload.subarray(0, 1024));

      const session = createSessionMock();
      const timeline: string[] = [];
      let writeEngineFile: Promise<void> | undefined;

      const host = createFakeHost({
        helloEngine: "0.1.0",
        onGet: (id, count) => {
          if (count === 1) {
            timeline.push("get:waiting");
            return { status: 200, body: { id, state: "waiting", download_id: "dl_1", reason: null } };
          }
          writeEngineFile = writeFile(enginePath, payload);
          timeline.push("get:receiving");
          return { status: 200, body: { id, state: "receiving", download_id: "dl_1", reason: null } };
        },
      });
      const fake = createFakeBrowser({
        connectHost: host.connectHost,
        browserFile: { path: browserPath, payload },
      });
      fake.downloads.cancel.mockImplementation(async (id: number) => {
        timeline.push(`cancel:${String(id)}`);
      });

      const pending = handle(downloadItem({ id: 42, filename: browserPath, fileSize: payload.length }), fake.browser);
      await waitForTimer();

      await vi.advanceTimersByTimeAsync(POLL_INTERVAL_MS);
      expect(fake.downloads.cancel).not.toHaveBeenCalled();
      expect(existsSync(browserPath)).toBe(true);

      await vi.advanceTimersByTimeAsync(POLL_INTERVAL_MS);
      const finalState = await pending;
      await writeEngineFile;

      expect(finalState).toBe("confirmed");
      expect(timeline).toEqual(["get:waiting", "get:receiving", "cancel:42"]);
      expect(fake.downloads.removeFile).toHaveBeenCalledWith(42);
      expect(fake.downloads.erase).toHaveBeenCalledWith({ id: 42 });
      expect(fake.downloads.resume).not.toHaveBeenCalled();
      expect(existsSync(browserPath)).toBe(false);
      expect(await readdir(dir)).toEqual(["archive.zip"]);
      expect(sha256(await readFile(enginePath))).toBe(expectedHash);
      expect(session.data["handoff:42"]).toMatchObject({ id: 42, captureId: "cap_1", state: "confirmed" });
    } finally {
      await rm(dir, { recursive: true, force: true });
    }
  });

  it("AC1 proxy integration: sends the browser fixed proxy with the capture", async () => {
    const proxy = {
      mode: "fixed_servers",
      rules: { singleProxy: { host: "127.0.0.1", port: 3128, scheme: "http" }, bypassList: ["localhost"] },
    };
    createSessionMock({}, proxy);
    const host = createFakeHost({
      helloEngine: "0.1.0",
      onPost: () => ({ status: 201, body: { id: "cap_proxy", state: "receiving", download_id: "dl_1", reason: null } }),
    });
    const fake = createFakeBrowser({ connectHost: host.connectHost });

    expect(await handle(downloadItem({ id: 45 }), fake.browser)).toBe("confirmed");

    expect(host.calls[0]?.body).toMatchObject({
      proxy: { type: "http", host: "127.0.0.1", port: 3128, bypass: ["localhost"] },
    });
    expect(fake.downloads.cancel).toHaveBeenCalledWith(45);
  });

  it("AC1 without proxy permission: sends the capture without a proxy", async () => {
    createSessionMock(
      {},
      { mode: "fixed_servers", rules: { singleProxy: { host: "proxy.test", port: 8080 } } },
      "controllable_by_this_extension",
      false,
    );
    const host = createFakeHost({
      helloEngine: "0.1.0",
      onPost: () => ({ status: 201, body: { id: "cap_direct", state: "receiving", download_id: "dl_1", reason: null } }),
    });
    const fake = createFakeBrowser({ connectHost: host.connectHost });

    expect(await handle(downloadItem({ id: 47 }), fake.browser)).toBe("confirmed");

    expect(host.calls.some((call) => call.method === "POST" && call.path === "/captures")).toBe(true);
    expect(host.calls[0]?.body).not.toHaveProperty("proxy");
    expect(fake.downloads.cancel).toHaveBeenCalledWith(47);
  });

  it("AC2 proxy integration: leaves a proxy controlled by another extension to the browser", async () => {
    createSessionMock(
      {},
      { mode: "fixed_servers", rules: { singleProxy: { host: "127.0.0.1", port: 3128 } } },
      "controlled_by_other_extensions",
    );
    const host = createFakeHost({ helloEngine: "0.1.0" });
    const fake = createFakeBrowser({ connectHost: host.connectHost });

    expect(await handle(downloadItem({ id: 46 }), fake.browser)).toBe("returned");

    expect(host.calls.some((call) => call.method === "POST" && call.path === "/captures")).toBe(false);
    expect(fake.downloads.resume).toHaveBeenCalledWith(46);
    expect(fake.downloads.cancel).not.toHaveBeenCalled();
  });

  it("AC2 integration: engine accepts but gets no data -> after 10 s browser resumes, DELETE is sent, exactly one file exists", async () => {
    const dir = await mkdtemp(join(tmpdir(), "xdwl-254-ac2-"));
    try {
      const payload = sampleZip(5_000_000);
      const expectedHash = sha256(payload);
      const browserPath = join(dir, "archive.zip");
      await writeFile(browserPath, payload.subarray(0, 512));

      const session = createSessionMock();
      const host = createFakeHost({ helloEngine: "0.1.0" });
      const fake = createFakeBrowser({
        connectHost: host.connectHost,
        browserFile: { path: browserPath, payload },
      });

      const pending = handle(downloadItem({ id: 9, filename: browserPath, fileSize: payload.length }), fake.browser);
      await waitForTimer();

      await vi.advanceTimersByTimeAsync(DATA_LIMIT_MS - 100);
      expect(fake.downloads.resume).not.toHaveBeenCalled();
      expect(host.calls.some((c) => c.method === "DELETE")).toBe(false);

      await vi.advanceTimersByTimeAsync(100);
      expect(await pending).toBe("returned");

      expect(host.calls.some((c) => c.method === "DELETE" && c.path === "/captures/cap_1")).toBe(true);
      expect(fake.downloads.resume).toHaveBeenCalledWith(9);
      expect(fake.downloads.cancel).not.toHaveBeenCalled();
      expect(await readdir(dir)).toEqual(["archive.zip"]);
      expect(sha256(await readFile(browserPath))).toBe(expectedHash);
      expect(session.data["handoff:9"]).toMatchObject({ id: 9, captureId: "cap_1", state: "returned" });
    } finally {
      await rm(dir, { recursive: true, force: true });
    }
  });

  it("uses a 20 s limit when hello reports no running engine, then 10 s for the next offer on the warm port", async () => {
    createSessionMock();
    const host = createFakeHost({ helloEngine: "" });
    const fake = createFakeBrowser({ connectHost: host.connectHost });

    const first = handle(downloadItem({ id: 10 }), fake.browser);
    await waitForTimer();
    await vi.advanceTimersByTimeAsync(DATA_LIMIT_MS);
    expect(fake.downloads.resume).not.toHaveBeenCalled();

    await vi.advanceTimersByTimeAsync(START_LIMIT_MS - DATA_LIMIT_MS);
    expect(await first).toBe("returned");
    expect(fake.downloads.resume).toHaveBeenCalledWith(10);

    const second = handle(downloadItem({ id: 11 }), fake.browser);
    await waitForTimer();
    await vi.advanceTimersByTimeAsync(DATA_LIMIT_MS);
    expect(await second).toBe("returned");
    expect(fake.downloads.resume).toHaveBeenCalledWith(11);
  });

  it.each([
    ["blob URL", { url: "blob:https://a.test/1", finalUrl: "blob:https://a.test/1" }],
    ["data URL", { url: "data:text/plain,hello", finalUrl: "data:text/plain,hello" }],
    ["file URL", { url: "file:///tmp/a.zip", finalUrl: "" }],
    ["invalid URL", { url: "not a url", finalUrl: "" }],
    ["already complete", { state: "complete" as const }],
  ])("leaves %s to the browser without pausing or offering", async (_label, overrides) => {
    createSessionMock();
    const host = createFakeHost({ helloEngine: "0.1.0" });
    const fake = createFakeBrowser({ connectHost: host.connectHost });

    expect(await handle(downloadItem(overrides), fake.browser)).toBe("returned");
    expect(fake.downloads.pause).not.toHaveBeenCalled();
    expect(host.calls).toHaveLength(0);
  });

  it("falls back to url when finalUrl is empty and confirms immediately when POST returns receiving", async () => {
    createSessionMock();
    const host = createFakeHost({
      helloEngine: "0.1.0",
      onPost: () => ({
        status: 201,
        body: { id: "cap_now", state: "receiving", download_id: "dl_1", reason: null } satisfies Capture,
      }),
    });
    const fake = createFakeBrowser({ connectHost: host.connectHost });

    expect(await handle(downloadItem({ id: 12, url: "http://a.test/f.bin", finalUrl: "" }), fake.browser)).toBe("confirmed");
    expect(host.calls[0]?.body).toMatchObject({ link: "http://a.test/f.bin" });
    expect(fake.downloads.cancel).toHaveBeenCalledWith(12);
  });

  it("resumes and does not send DELETE when POST fails, returns refused, or GET returns refused", async () => {
    createSessionMock();
    const failHost = createFakeHost({ disconnectOnHello: true });
    const failBrowser = createFakeBrowser({ connectHost: failHost.connectHost });
    expect(await handle(downloadItem({ id: 20 }), failBrowser.browser)).toBe("returned");
    expect(failBrowser.downloads.resume).toHaveBeenCalledWith(20);

    const postRefusedHost = createFakeHost({
      helloEngine: "0.1.0",
      onPost: () => ({
        status: 201,
        body: { id: "cap_ref", state: "refused", download_id: null, reason: "policy" } satisfies Capture,
      }),
    });
    const postRefusedBrowser = createFakeBrowser({ connectHost: postRefusedHost.connectHost });
    expect(await handle(downloadItem({ id: 21 }), postRefusedBrowser.browser)).toBe("returned");
    expect(postRefusedBrowser.downloads.resume).toHaveBeenCalledWith(21);
    expect(postRefusedHost.calls.some((c) => c.method === "DELETE")).toBe(false);

    const getRefusedHost = createFakeHost({
      helloEngine: "0.1.0",
      onGet: (id) => ({
        status: 200,
        body: { id, state: "refused", download_id: null, reason: "size" } satisfies Capture,
      }),
    });
    const getRefusedBrowser = createFakeBrowser({ connectHost: getRefusedHost.connectHost });
    const pending = handle(downloadItem({ id: 22 }), getRefusedBrowser.browser);
    await waitForTimer();
    await vi.advanceTimersByTimeAsync(POLL_INTERVAL_MS);
    expect(await pending).toBe("returned");
    expect(getRefusedBrowser.downloads.resume).toHaveBeenCalledWith(22);
    expect(getRefusedHost.calls.some((c) => c.method === "DELETE")).toBe(false);
  });

  it("shows cookie help after a refused capture when cookie permission is missing", async () => {
    createSessionMock();
    const host = createFakeHost({
      helloEngine: "0.1.0",
      onPost: () => ({
        status: 201,
        body: { id: "cap_auth", state: "refused", download_id: null, reason: "source.refused" } satisfies Capture,
      }),
    });
    const fake = createFakeBrowser({ connectHost: host.connectHost });
    const help = vi.fn();

    expect(await handle(downloadItem({ id: 62 }), fake.browser, help)).toBe("returned");
    expect(fake.downloads.resume).toHaveBeenCalledWith(62);
    expect(help).toHaveBeenCalledOnce();
  });

  it("handles GET errors by sending DELETE, confirming on 409 capture.confirmed and returning on 404/other errors", async () => {
    createSessionMock();
    const confirmedHost = createFakeHost({
      helloEngine: "0.1.0",
      onGet: () => ({ status: 500, body: { code: "internal.error" } }),
      onDelete: () => ({ status: 409, body: { code: "capture.confirmed" } }),
    });
    const confirmedBrowser = createFakeBrowser({ connectHost: confirmedHost.connectHost });
    const p1 = handle(downloadItem({ id: 30 }), confirmedBrowser.browser);
    await waitForTimer();
    await vi.advanceTimersByTimeAsync(POLL_INTERVAL_MS);
    expect(await p1).toBe("confirmed");
    expect(confirmedBrowser.downloads.cancel).toHaveBeenCalledWith(30);

    const missingHost = createFakeHost({
      helloEngine: "0.1.0",
      onGet: () => ({ status: 404, body: { code: "capture.missing" } }),
      onDelete: () => ({ status: 404, body: { code: "capture.missing" } }),
    });
    const missingBrowser = createFakeBrowser({ connectHost: missingHost.connectHost });
    const p2 = handle(downloadItem({ id: 31 }), missingBrowser.browser);
    await waitForTimer();
    await vi.advanceTimersByTimeAsync(POLL_INTERVAL_MS);
    expect(await p2).toBe("returned");
    expect(missingBrowser.downloads.resume).toHaveBeenCalledWith(31);
  });

  it("handles browser finishing first via onChanged or search, and ignores browser cleanup errors", async () => {
    createSessionMock();
    const host1 = createFakeHost({ helloEngine: "0.1.0" });
    const browser1 = createFakeBrowser({ connectHost: host1.connectHost });
    const p1 = handle(downloadItem({ id: 40 }), browser1.browser);
    await waitForTimer();
    await vi.advanceTimersByTimeAsync(100);
    browser1.emitChange({ id: 999, state: { current: "complete" } });
    browser1.emitChange({ id: 40, state: { current: "in_progress" } });
    browser1.emitChange({ id: 40, state: { current: "complete" } });
    expect(await p1).toBe("returned");
    expect(host1.calls.some((c) => c.method === "DELETE")).toBe(true);
    expect(browser1.listeners.size).toBe(0);

    const host2 = createFakeHost({
      helloEngine: "0.1.0",
      onDelete: () => ({ status: 409, body: { code: "capture.confirmed" } }),
    });
    const browser2 = createFakeBrowser({ connectHost: host2.connectHost, initialState: "complete" });
    browser2.downloads.cancel.mockRejectedValue(new Error("gone"));
    browser2.downloads.removeFile.mockRejectedValue(new Error("gone"));
    browser2.downloads.erase.mockRejectedValue(new Error("gone"));
    expect(await handle(downloadItem({ id: 41 }), browser2.browser)).toBe("confirmed");

    const host3 = createFakeHost({
      helloEngine: "0.1.0",
      onGet: (id) => ({ status: 200, body: { id, state: "receiving", download_id: "dl_1", reason: null } }),
    });
    const browser3 = createFakeBrowser({ connectHost: host3.connectHost });
    browser3.downloads.search.mockRejectedValue(new Error("unavailable"));
    const p3 = handle(downloadItem({ id: 43 }), browser3.browser);
    await waitForTimer();
    await vi.advanceTimersByTimeAsync(POLL_INTERVAL_MS);
    expect(await p3).toBe("confirmed");

    const host4 = createFakeHost({
      helloEngine: "0.1.0",
      onGet: () => ({ status: 500, body: { code: "internal.error" } }),
    });
    const browser4 = createFakeBrowser({ connectHost: host4.connectHost });
    browser4.downloads.search.mockResolvedValue([]);
    browser4.downloads.resume.mockRejectedValue(new Error("gone"));
    const p4 = handle(downloadItem({ id: 44 }), browser4.browser);
    await waitForTimer();
    await vi.advanceTimersByTimeAsync(POLL_INTERVAL_MS);
    expect(await p4).toBe("returned");
  });

  it("resumes pending entries from chrome.storage.session after a service worker restart", async () => {
    const now = Date.now();
    const session = createSessionMock({
      otherKey: { ignored: true },
      "handoff:bad1": null,
      "handoff:bad2": "text",
      "handoff:bad3": { id: "nope", deadline: now + 5000, state: "offered", captureId: "c" },
      "handoff:bad4": { id: 99, deadline: "nope", state: "offered", captureId: "c" },
      "handoff:50": { id: 50, captureId: "cap_done", state: "confirmed", deadline: now + 5000 } satisfies HandoffEntry,
      "handoff:51": { id: 51, captureId: "cap_ret", state: "returned", deadline: now + 5000 } satisfies HandoffEntry,
      "handoff:52": { id: 52, captureId: null, state: "seen", deadline: now + 5000 } satisfies HandoffEntry,
      "handoff:53": { id: 53, captureId: "cap_live", state: "offered", deadline: now + 5000 } satisfies HandoffEntry,
      "handoff:54": { id: 54, captureId: "cap_expired", state: "offered", deadline: now - 100 } satisfies HandoffEntry,
      "handoff:55": { id: 55, captureId: "cap_late_ok", state: "offered", deadline: now - 100 } satisfies HandoffEntry,
    });

    const host = createFakeHost({
      helloEngine: "0.1.0",
      onGet: (id) => ({
        status: 200,
        body: { id, state: "receiving", download_id: "dl_53", reason: null } satisfies Capture,
      }),
      onDelete: (id) =>
        id === "cap_late_ok"
          ? { status: 409, body: { code: "capture.confirmed" } }
          : { status: 204, body: null },
    });
    const fake = createFakeBrowser({ connectHost: host.connectHost });

    const results = await resumePending(fake.browser);

    expect(results).toEqual(
      new Map<number, State>([
        [52, "returned"],
        [53, "confirmed"],
        [54, "returned"],
        [55, "confirmed"],
      ]),
    );
    expect(fake.downloads.resume).toHaveBeenCalledWith(52);
    expect(fake.downloads.cancel).toHaveBeenCalledWith(53);
    expect(fake.downloads.resume).toHaveBeenCalledWith(54);
    expect(fake.downloads.cancel).toHaveBeenCalledWith(55);
    expect(session.data["handoff:53"]).toMatchObject({ state: "confirmed" });
    expect(session.data["handoff:54"]).toMatchObject({ state: "returned" });
    expect(session.data["handoff:55"]).toMatchObject({ state: "confirmed" });
  });

  it("works safely when chrome.storage.session is missing or rejects", async () => {
    vi.stubGlobal("chrome", proxyApi());
    const host = createFakeHost({
      onPost: () => ({
        status: 201,
        body: { id: "cap_no_store", state: "receiving", download_id: "dl_1", reason: null } satisfies Capture,
      }),
    });
    const fake = createFakeBrowser({ connectHost: host.connectHost });
    expect(await resumePending(fake.browser)).toEqual(new Map());
    expect(await handle(downloadItem({ id: 60 }), fake.browser)).toBe("confirmed");

    vi.stubGlobal("chrome", {
      ...proxyApi(),
      storage: {
        session: {
          get: vi.fn(async () => {
            throw new Error("storage failed");
          }),
          set: vi.fn(async () => {
            throw new Error("storage failed");
          }),
        },
      },
    });
    expect(await resumePending(fake.browser)).toEqual(new Map());
    expect(await handle(downloadItem({ id: 61 }), fake.browser)).toBe("confirmed");
  });

  it("asks policy before pausing, reports leaves and cookie misses, and records engine_off", async () => {
    createSessionMock();
    const misses: CaptureMiss[] = [];
    const engineOff: Omit<CaptureMiss, "reason">[] = [];
    const policy: HandoffPolicy = {
      current: async () => ({ ...DEFAULT_POLICY, min_bytes: 5_000_000, skip_sites: ["bank.vn"] }),
      reportMiss: async (miss) => void misses.push(miss),
      recordEngineOff: async (miss) => void engineOff.push(miss),
      isKeyHeld: () => false,
    };

    const host = createFakeHost({ helloEngine: "0.1.0" });
    const fake = createFakeBrowser({ connectHost: host.connectHost });

    // Small file (2 MB < 5 MB) is left without pausing or calling POST /captures.
    expect(
      await handle(
        downloadItem({ id: 70, fileSize: 2_000_000, filename: "", referrer: undefined, incognito: undefined }),
        fake.browser,
        undefined,
        policy,
      ),
    ).toBe("returned");
    expect(fake.downloads.pause).not.toHaveBeenCalled();
    expect(host.calls).toHaveLength(0);
    expect(misses[0]?.reason).toBe("small");

    // 403 error from POST /captures is not treated as engine_off.
    const errorHost = createFakeHost({
      helloEngine: "0.1.0",
      onPost: () => ({ status: 403, body: { code: "capture.refused" } }),
    });
    const errorBrowser = createFakeBrowser({ connectHost: errorHost.connectHost });
    expect(await handle(downloadItem({ id: 77, fileSize: 6_000_000 }), errorBrowser.browser, undefined, policy)).toBe("returned");
    expect(engineOff).toHaveLength(0);

    // Skipped site (bank.vn) is left without pausing or calling POST /captures.
    expect(
      await handle(
        downloadItem({ id: 71, url: "https://bank.vn/doc.zip", finalUrl: "https://bank.vn/doc.zip", fileSize: 0 }),
        fake.browser,
        undefined,
        policy,
      ),
    ).toBe("returned");
    expect(misses[1]?.reason).toBe("site");

    // Blob without referrer hits referrer fallback in browser_then_file path.
    expect(
      await handle(
        downloadItem({ id: 74, url: "blob:https://bank.vn/doc", finalUrl: "blob:https://bank.vn/doc", referrer: undefined, fileSize: 6_000_000 }),
        fake.browser,
        undefined,
        policy,
      ),
    ).toBe("returned");

    // Engine off when policy says take records engine_off in session.
    const deadHost = createFakeHost({ disconnectOnHello: true });
    const deadBrowser = createFakeBrowser({ connectHost: deadHost.connectHost });
    expect(await handle(downloadItem({ id: 72, fileSize: 6_000_000 }), deadBrowser.browser, undefined, policy)).toBe("returned");
    expect(engineOff).toHaveLength(1);
    expect(engineOff[0]?.name).toBe("archive.zip");

    // Refused capture without cookie permission reports cookie miss and calls cookie help.
    const refusedHost = createFakeHost({
      helloEngine: "0.1.0",
      onPost: () => ({ status: 201, body: { id: "cap_c", state: "refused", download_id: null, reason: "source.refused" } }),
    });
    const refusedBrowser = createFakeBrowser({ connectHost: refusedHost.connectHost });
    const help = vi.fn(async () => {
      throw new Error("tab closed");
    });
    expect(await handle(downloadItem({ id: 73, fileSize: 6_000_000 }), refusedBrowser.browser, help, policy)).toBe("returned");
    expect(help).toHaveBeenCalledOnce();
    expect(misses.at(-1)?.reason).toBe("cookie");

    // Refused capture WITH cookie permission skips cookie help and cookie miss.
    vi.stubGlobal("chrome", {
      permissions: { contains: vi.fn(async () => true) },
      cookies: { getAll: vi.fn(async () => []) },
      proxy: { settings: { get: vi.fn(async () => ({ levelOfControl: "controllable_by_this_extension", value: { mode: "direct" } })) } },
      storage: { session: { get: vi.fn(async () => ({})), set: vi.fn(async () => undefined) } },
    });
    const help2 = vi.fn();
    expect(await handle(downloadItem({ id: 75, fileSize: 6_000_000 }), refusedBrowser.browser, help2, policy)).toBe("returned");
    expect(help2).not.toHaveBeenCalled();

    // Resumed pending entry that gets refused has no refusal context.
    createSessionMock({
      "handoff:76": { id: 76, captureId: "cap_ref_resumed", state: "offered", deadline: Date.now() + 5000 } satisfies HandoffEntry,
    });
    const resumedRefHost = createFakeHost({
      helloEngine: "0.1.0",
      onGet: (id) => ({ status: 200, body: { id, state: "refused", download_id: null, reason: "source.refused" } }),
    });
    const resumedRefBrowser = createFakeBrowser({ connectHost: resumedRefHost.connectHost });
    expect((await resumePending(resumedRefBrowser.browser)).get(76)).toBe("returned");
  });
});
