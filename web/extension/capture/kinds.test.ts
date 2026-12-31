import { createServer, get, type Server } from "node:http";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import type { AddressInfo } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, expect, it, vi } from "vitest";
import { PROTOCOL_VERSION, type HostPort } from "../bridge/port.ts";
import type { Browser } from "../browsers/index.ts";
import { handle, type HandoffPolicy } from "./handoff.ts";
import { captureKey } from "./key.ts";
import { finishedInput, hadData, knownOnce, linkOf, route } from "./kinds.ts";
import { DEFAULT_POLICY, type CaptureMiss, type CapturePolicy } from "./policy.ts";

const ALLOW_ALL: HandoffPolicy = {
  current: async (): Promise<CapturePolicy> => ({ ...DEFAULT_POLICY, types: ["*"], min_bytes: 0, private_windows: true }),
  reportMiss: async () => undefined,
  recordEngineOff: async () => undefined,
};

type Handler<A extends unknown[]> = (...args: A) => void;
type DownloadState = "in_progress" | "interrupted" | "complete";

const CREATED = { id: "cap_file", state: "receiving", download_id: "dl_1", reason: null };

const CATEGORIES: readonly (readonly [string, readonly string[]])[] = [
  ["Video", ["mp4", "mkv", "avi", "mov", "webm"]],
  ["Nhạc", ["mp3", "flac", "m4a", "ogg", "wav"]],
  ["Tài liệu", ["pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "txt", "epub"]],
  ["Phần mềm", ["exe", "msi", "dmg", "pkg", "deb", "rpm", "appimage", "apk"]],
  ["File nén", ["zip", "rar", "7z", "tar", "gz", "bz2", "xz", "iso"]],
];

class FakePort implements HostPort {
  private messages: Handler<[unknown]>[] = [];
  private closes: Handler<[]>[] = [];
  onMessage = { addListener: (callback: Handler<[unknown]>) => void this.messages.push(callback) };
  onDisconnect = { addListener: (callback: Handler<[]>) => void this.closes.push(callback) };
  constructor(private readonly onSend: (message: unknown, port: FakePort) => void) {}
  postMessage(message: unknown): void {
    this.onSend(message, this);
  }
  say(message: unknown): void {
    for (const callback of this.messages) callback(message);
  }
  close(): void {
    for (const callback of this.closes) callback();
  }
}

interface HostCall {
  method: string;
  path: string;
  headers: [string, string][];
  body: unknown;
}

interface CallMessage {
  type: "call";
  id: number;
  method: string;
  path: string;
  headers: [string, string][];
  body: unknown;
}

function isCall(message: { type: string }): message is CallMessage {
  return message.type === "call";
}

function createHost(onPost?: (body: unknown) => { status: number; body: unknown }) {
  const calls: HostCall[] = [];
  function handleMessage(raw: unknown, port: FakePort): void {
    const message = raw as { type: string };
    if (!isCall(message)) {
      queueMicrotask(() => port.say({ type: "hello", version: PROTOCOL_VERSION, engine: "0.1.0" }));
      return;
    }
    calls.push({ method: message.method, path: message.path, headers: message.headers, body: message.body });
    const answer = onPost?.(message.body) ?? { status: 201, body: CREATED };
    queueMicrotask(() => port.say({ type: "reply", id: message.id, status: answer.status, body: answer.body }));
  }
  function connectHost(): chrome.runtime.Port {
    return new FakePort(handleMessage) as unknown as chrome.runtime.Port;
  }
  return { calls, connectHost };
}

function createBrowser(connectHost: () => chrome.runtime.Port, state: DownloadState = "in_progress") {
  const listeners = new Set<(delta: chrome.downloads.DownloadDelta) => void>();
  let current = state;
  const downloads = {
    pause: vi.fn(async () => undefined),
    resume: vi.fn(async () => undefined),
    cancel: vi.fn(async () => undefined),
    removeFile: vi.fn(async () => undefined),
    erase: vi.fn(async () => []),
    search: vi.fn(async (query: chrome.downloads.DownloadQuery) => [
      { id: query.id ?? 0, state: current } as chrome.downloads.DownloadItem,
    ]),
    onCreated: { addListener: vi.fn(), removeListener: vi.fn() },
    onChanged: {
      addListener: vi.fn((callback: (delta: chrome.downloads.DownloadDelta) => void) => void listeners.add(callback)),
      removeListener: vi.fn((callback: (delta: chrome.downloads.DownloadDelta) => void) => void listeners.delete(callback)),
    },
  };
  const browser: Browser = {
    name: "chrome",
    canStopRequests: false,
    downloads: downloads as unknown as typeof chrome.downloads,
    menus: {} as typeof chrome.contextMenus,
    connectHost,
  };
  function emit(delta: chrome.downloads.DownloadDelta): void {
    if (delta.state?.current !== undefined) current = delta.state.current as DownloadState;
    for (const listener of listeners) listener(delta);
  }
  return { browser, downloads, emit, listeners };
}

function download(overrides: Partial<chrome.downloads.DownloadItem> = {}): chrome.downloads.DownloadItem {
  return {
    id: 1,
    url: "https://files.example.test/archive.zip",
    finalUrl: "https://files.example.test/archive.zip",
    referrer: "https://files.example.test/page",
    filename: "/downloads/archive.zip",
    fileSize: 12,
    incognito: false,
    state: "in_progress",
    bytesReceived: 0,
    ...overrides,
  } as chrome.downloads.DownloadItem;
}

function categoryOf(name: string): string {
  const ext = name.split(".").pop()?.toLowerCase() ?? "";
  for (const [label, extensions] of CATEGORIES) {
    if (extensions.includes(ext)) return label;
  }
  return "Khác";
}

function listed(body: unknown): { name: string | null; state: "completed"; category: string; size: number } {
  const filed = body as { name: string | null; finished: { size: number } };
  return {
    name: filed.name,
    state: "completed",
    category: categoryOf(filed.name ?? ""),
    size: filed.finished.size,
  };
}

async function waitForCalls(calls: unknown[], count: number): Promise<void> {
  while (calls.length < count) {
    await new Promise<void>((resolve) => setTimeout(resolve, 5));
  }
}

/** Lets the events that are already on their way run: for a call that must NOT happen. */
async function settle(): Promise<void> {
  await new Promise<void>((resolve) => setTimeout(resolve, 50));
}

function listen(server: Server): Promise<void> {
  return new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", () => resolve());
  });
}

function closeServer(server: Server): Promise<void> {
  return new Promise((resolve, reject) => {
    server.close((error) => {
      if (error !== undefined) reject(error);
      else resolve();
    });
  });
}

function ask(url: string): Promise<{ status: number; body: Buffer }> {
  return new Promise((resolve, reject) => {
    const request = get(url, (response) => {
      const chunks: Buffer[] = [];
      response.on("data", (chunk: Buffer) => chunks.push(chunk));
      response.on("end", () => resolve({ status: response.statusCode ?? 0, body: Buffer.concat(chunks) }));
    });
    request.on("error", reject);
  });
}

describe("route and finished input", () => {
  it.each([
    ["blob URL", { url: "blob:https://a.test/1", finalUrl: "blob:https://a.test/1" }, false, "browser_then_file"],
    ["data URL", { url: "data:text/plain,hello", finalUrl: "data:text/plain,hello" }, false, "browser_then_file"],
    ["once link", { url: "https://a.test/f.csv", finalUrl: "https://a.test/f.csv" }, true, "browser_then_file"],
    ["http download", { url: "http://a.test/f.bin", finalUrl: "" }, false, "app"],
    ["https download", { url: "https://a.test/f.bin", finalUrl: "https://a.test/f.bin" }, false, "app"],
    ["finished http download", { state: "complete" as const }, false, "browser"],
    ["file URL", { url: "file:///tmp/a.zip", finalUrl: "" }, false, "browser"],
    ["invalid URL", { url: "not a url", finalUrl: "" }, false, "browser"],
  ])("routes a %s to %s", (_label, overrides, once, expected) => {
    expect(route(download(overrides), once)).toBe(expected);
  });

  it.each([
    ["403 after data", { error: "SERVER_FORBIDDEN" as const, bytesReceived: 4 }, true],
    ["403 before data", { error: "SERVER_FORBIDDEN" as const, bytesReceived: 0 }, false],
    ["403 without a byte count", { error: "SERVER_FORBIDDEN" as const, bytesReceived: undefined }, false],
    ["another error after data", { error: "NETWORK_FAILED" as const, bytesReceived: 4 }, false],
  ])("knownOnce is %s", (_label, overrides, expected) => {
    const item = download(overrides);
    expect(knownOnce(item)).toBe(expected);
    expect(hadData(item)).toBe((overrides.bytesReceived ?? 0) > 0);
  });

  it("builds the finished capture from the browser file", () => {
    const bare = download({ url: "blob:https://a.test/1", finalUrl: "", referrer: undefined, incognito: undefined });
    expect(linkOf(bare)).toBe("blob:https://a.test/1");
    expect(finishedInput(bare, "", 1)).toEqual({
      link: "blob:https://a.test/1",
      method: "GET",
      page: "",
      headers: [],
      size: 1,
      name: null,
      private: false,
      finished: { path: "", size: 1 },
    });
    const named = download({ referrer: "https://a.test/p", incognito: true, finalUrl: "https://a.test/x" });
    expect(finishedInput(named, "C:\\Users\\me\\report.csv", 8)).toMatchObject({
      link: "https://a.test/x",
      page: "https://a.test/p",
      private: true,
      name: "report.csv",
    });
    expect(finishedInput(download(), "a/b/", 2).name).toBeNull();
    expect(finishedInput(download(), "a\\b", 2).name).toBe("b");
  });
});

describe("page files and one-time links", () => {
  it("AC1 files a blob CSV when the browser finishes it, and the file stays on disk", async () => {
    const dir = await mkdtemp(join(tmpdir(), "xdwl-282-ac1-"));
    try {
      const csv = new TextEncoder().encode("name,qty\nalpha,1\n");
      const filePath = join(dir, "report.csv");
      await writeFile(filePath, csv);
      const host = createHost();
      const fake = createBrowser(host.connectHost);
      const help = vi.fn();
      const item = download({
        id: 28201,
        url: "blob:https://shop.test/1",
        finalUrl: "blob:https://shop.test/1",
        referrer: "https://shop.test/orders",
        filename: filePath,
        fileSize: csv.byteLength,
        mime: "text/csv",
        state: "in_progress",
      });

      expect(await handle(item, fake.browser, help, ALLOW_ALL)).toBe("returned");
      expect(fake.downloads.pause).not.toHaveBeenCalled();
      expect(fake.downloads.cancel).not.toHaveBeenCalled();
      expect(host.calls).toHaveLength(0);
      expect(new Uint8Array(await readFile(filePath))).toEqual(csv);

      fake.emit({ id: 28201, state: { current: "complete", previous: "in_progress" } });
      await waitForCalls(host.calls, 1);

      const call = host.calls[0];
      expect(call).toMatchObject({ method: "POST", path: "/captures" });
      expect(call?.body).toMatchObject({
        link: "blob:https://shop.test/1",
        method: "GET",
        page: "https://shop.test/orders",
        headers: [],
        size: csv.byteLength,
        name: "report.csv",
        private: false,
        finished: { path: filePath.replaceAll("\\", "/"), size: csv.byteLength },
      });
      expect(call?.body).not.toHaveProperty("body_base64");
      expect(call?.headers).toEqual([["Idempotency-Key", await captureKey("GET", "blob:https://shop.test/1", null)]]);
      expect(listed(call?.body)).toEqual({
        name: "report.csv",
        state: "completed",
        category: "Khác",
        size: csv.byteLength,
      });
      expect(help).not.toHaveBeenCalled();
      expect(fake.downloads.removeFile).not.toHaveBeenCalled();
      expect(new Uint8Array(await readFile(filePath))).toEqual(csv);
    } finally {
      await rm(dir, { recursive: true, force: true });
    }
  });

  it("files a finished data URL once and keeps the browser file", async () => {
    const host = createHost();
    const fake = createBrowser(host.connectHost, "complete");
    const item = download({
      id: 28202,
      url: "data:text/plain,hello",
      finalUrl: "data:text/plain,hello",
      filename: "/downloads/note.txt",
      fileSize: 5,
      state: "complete",
    });

    expect(await handle(item, fake.browser, undefined, ALLOW_ALL)).toBe("returned");
    expect(host.calls).toHaveLength(1);
    expect(listed(host.calls[0]?.body)).toEqual({ name: "note.txt", state: "completed", category: "Tài liệu", size: 5 });
    expect(fake.downloads.onChanged.removeListener).toHaveBeenCalled();
    expect(fake.downloads.pause).not.toHaveBeenCalled();
    expect(fake.downloads.cancel).not.toHaveBeenCalled();

    expect(await handle(item, fake.browser, undefined, ALLOW_ALL)).toBe("returned");
    expect(host.calls).toHaveLength(1);
  });

  it("sends a Windows path with slashes", async () => {
    const host = createHost();
    const fake = createBrowser(host.connectHost, "complete");
    const item = download({
      id: 28203,
      url: "blob:https://shop.test/2",
      finalUrl: "blob:https://shop.test/2",
      filename: "C:\\Users\\me\\Downloads\\report.csv",
      fileSize: 4,
      state: "complete",
    });

    expect(await handle(item, fake.browser, undefined, ALLOW_ALL)).toBe("returned");
    expect(host.calls[0]?.body).toMatchObject({
      name: "report.csv",
      finished: { path: "C:/Users/me/Downloads/report.csv", size: 4 },
    });
  });

  it("files an empty page file", async () => {
    const host = createHost();
    const fake = createBrowser(host.connectHost, "complete");
    await handle(download({
      id: 28204,
      url: "blob:https://shop.test/3",
      finalUrl: "blob:https://shop.test/3",
      filename: "/downloads/empty.csv",
      fileSize: 0,
      state: "complete",
    }), fake.browser, undefined, ALLOW_ALL);
    expect(host.calls[0]?.body).toMatchObject({ finished: { size: 0 }, name: "empty.csv" });
  });

  it.each([
    ["a fractional size", 28231, { fileSize: 1.5 }],
    ["a negative size", 28232, { fileSize: -1 }],
    ["no size", 28233, { fileSize: undefined }],
    ["a blank name", 28234, { filename: "" }],
    ["no name", 28235, { filename: undefined }],
  ])("does not file a finished blob with %s", async (_label, id, overrides) => {
    const host = createHost();
    const fake = createBrowser(host.connectHost, "complete");
    const result = await handle(download({
      id,
      url: "blob:https://a.test/1",
      finalUrl: "blob:https://a.test/1",
      state: "complete",
      filename: "/tmp/report.csv",
      fileSize: 4,
      ...overrides,
    }), fake.browser, undefined, ALLOW_ALL);
    expect(result).toBe("returned");
    expect(host.calls).toHaveLength(0);
  });

  it("files from the original item when search fails or finds nothing", async () => {
    const thrown = createHost();
    const throwing = createBrowser(thrown.connectHost, "complete");
    throwing.downloads.search.mockRejectedValueOnce(new Error("search failed"));
    await handle(download({
      id: 28236,
      url: "blob:https://a.test/search-throw",
      finalUrl: "blob:https://a.test/search-throw",
      filename: "/downloads/report.csv",
      fileSize: 4,
      state: "complete",
    }), throwing.browser, undefined, ALLOW_ALL);
    expect(thrown.calls[0]?.body).toMatchObject({ name: "report.csv", finished: { path: "/downloads/report.csv", size: 4 } });

    const empty = createHost();
    const missing = createBrowser(empty.connectHost, "complete");
    missing.downloads.search.mockResolvedValueOnce([]);
    await handle(download({
      id: 28237,
      url: "blob:https://a.test/search-empty",
      finalUrl: "blob:https://a.test/search-empty",
      filename: "/downloads/note.txt",
      fileSize: 2,
      state: "complete",
    }), missing.browser, undefined, ALLOW_ALL);
    expect(empty.calls[0]?.body).toMatchObject({ name: "note.txt", finished: { size: 2 } });
  });

  it("ignores unrelated changes and files the blob when it completes", async () => {
    const host = createHost();
    const fake = createBrowser(host.connectHost);
    const item = download({
      id: 28240,
      url: "blob:https://a.test/watch",
      finalUrl: "blob:https://a.test/watch",
      filename: "/downloads/report.csv",
      fileSize: 4,
      state: "in_progress",
    });
    expect(await handle(item, fake.browser, undefined, ALLOW_ALL)).toBe("returned");
    fake.emit({ id: 7, state: { current: "complete" } });
    fake.emit({ id: 28240 });
    fake.emit({ id: 28240, state: { current: "in_progress" } });
    expect(host.calls).toHaveLength(0);

    fake.emit({ id: 28240, state: { current: "complete" } });
    await waitForCalls(host.calls, 1);
    expect(listed(host.calls[0]?.body)).toEqual({ name: "report.csv", state: "completed", category: "Khác", size: 4 });
  });

  it("does not file a blob the browser interrupts", async () => {
    const host = createHost();
    const fake = createBrowser(host.connectHost);
    await handle(download({
      id: 28241,
      url: "blob:https://a.test/stop",
      finalUrl: "blob:https://a.test/stop",
      filename: "/downloads/report.csv",
      fileSize: 4,
      state: "in_progress",
    }), fake.browser, undefined, ALLOW_ALL);
    fake.emit({ id: 28241, state: { current: "interrupted" } });
    fake.emit({ id: 28241, state: { current: "complete" } });
    await settle();
    expect(host.calls).toHaveLength(0);
    expect(fake.listeners.size).toBe(0);
  });

  it("retries filing after the host rejects the capture", async () => {
    let status = 500;
    const host = createHost(() => ({
      status,
      body: status === 201 ? CREATED : { code: "capture.failed" },
    }));
    const fake = createBrowser(host.connectHost, "complete");
    const item = download({
      id: 28242,
      url: "blob:https://a.test/retry",
      finalUrl: "blob:https://a.test/retry",
      filename: "/downloads/report.csv",
      fileSize: 4,
      state: "complete",
    });
    expect(await handle(item, fake.browser, undefined, ALLOW_ALL)).toBe("returned");
    expect(host.calls).toHaveLength(1);
    status = 201;
    expect(await handle(item, fake.browser, undefined, ALLOW_ALL)).toBe("returned");
    expect(host.calls).toHaveLength(2);
  });

  it("AC2 keeps a one-time file after Serve then 403 without a third request or an error", async () => {
    const payload = Buffer.from("name,qty\nalpha,1\n");
    let hits = 0;
    const server = createServer((_request, response) => {
      hits += 1;
      if (hits === 1) {
        response.writeHead(200, { "content-type": "text/csv" });
        response.end(payload);
        return;
      }
      response.writeHead(403);
      response.end("no");
    });
    const dir = await mkdtemp(join(tmpdir(), "xdwl-282-ac2-"));
    try {
      await listen(server);
      const address = server.address() as AddressInfo;
      const url = `http://127.0.0.1:${String(address.port)}/once.csv`;
      const first = await ask(url);
      const filePath = join(dir, "once.csv");
      await writeFile(filePath, first.body);
      const second = await ask(url);

      const host = createHost();
      const fake = createBrowser(host.connectHost, "interrupted");
      const help = vi.fn();
      const item = download({
        id: 28250,
        url,
        finalUrl: url,
        referrer: "https://shop.test/orders",
        filename: filePath,
        fileSize: first.body.length,
        bytesReceived: first.body.length,
        state: "interrupted",
        error: "SERVER_FORBIDDEN",
        mime: "text/csv",
      });

      expect(first.status).toBe(200);
      expect(second.status).toBe(403);
      expect(await handle(item, fake.browser, help, ALLOW_ALL)).toBe("returned");
      expect(hits).toBeLessThanOrEqual(2);
      expect(hits).toBe(2);
      expect(await readFile(filePath)).toEqual(first.body);
      expect(host.calls).toHaveLength(1);
      expect(host.calls[0]?.body).toMatchObject({
        link: url,
        method: "GET",
        finished: { path: filePath.replaceAll("\\", "/"), size: first.body.length },
        name: "once.csv",
      });
      expect(host.calls[0]?.body).not.toHaveProperty("body_base64");
      expect(listed(host.calls[0]?.body)).toEqual({
        name: "once.csv",
        state: "completed",
        category: "Khác",
        size: first.body.length,
      });
      expect(help).not.toHaveBeenCalled();
      expect(fake.downloads.pause).not.toHaveBeenCalled();
      expect(fake.downloads.cancel).not.toHaveBeenCalled();
      expect(fake.downloads.resume).not.toHaveBeenCalled();
    } finally {
      await rm(dir, { recursive: true, force: true });
      await closeServer(server);
    }
  });

  it("asks capture policy for blob and once files, reports misses, and records engine_off", async () => {
    const misses: CaptureMiss[] = [];
    const engineOff: Omit<CaptureMiss, "reason">[] = [];

    const host = createHost();
    const fake = createBrowser(host.connectHost, "complete");
    const restricted: HandoffPolicy = {
      current: async () => ({ ...DEFAULT_POLICY, enabled: false }),
      reportMiss: async (miss) => {
        misses.push(miss);
      },
      recordEngineOff: async (miss) => {
        engineOff.push(miss);
      },
    };
    await handle(download({
      id: 28260,
      url: "blob:https://shop.test/off",
      finalUrl: "blob:https://shop.test/off",
      filename: "/downloads/a.zip",
      fileSize: 1_000_000,
      state: "complete",
    }), fake.browser, undefined, restricted);
    expect(host.calls).toHaveLength(0);
    expect(misses[0]?.reason).toBe("off");

    const skipOnce: HandoffPolicy = {
      current: async () => ({ ...DEFAULT_POLICY, skip_sites: ["bank.vn"], min_bytes: 0 }),
      reportMiss: async (miss) => {
        misses.push(miss);
      },
      recordEngineOff: async () => undefined,
    };
    await handle(download({
      id: 28261,
      url: "https://bank.vn/once.zip",
      finalUrl: "https://bank.vn/once.zip",
      filename: "/downloads/once.zip",
      fileSize: 100,
      bytesReceived: 100,
      state: "interrupted",
      error: "SERVER_FORBIDDEN",
    }), fake.browser, undefined, skipOnce);
    expect(host.calls).toHaveLength(0);
    expect(misses.at(-1)?.reason).toBe("once");

    const sizeChecked: HandoffPolicy = {
      current: async () => ({ ...DEFAULT_POLICY, types: ["*"], min_bytes: 500 }),
      reportMiss: async (miss) => {
        misses.push(miss);
      },
      recordEngineOff: async () => undefined,
    };
    const fake2 = createBrowser(host.connectHost, "in_progress");
    const pendingItem = download({
      id: 28262,
      url: "blob:https://shop.test/tiny",
      finalUrl: "blob:https://shop.test/tiny",
      filename: "/downloads/tiny.zip",
      fileSize: -1,
      state: "in_progress",
    });
    await handle(pendingItem, fake2.browser, undefined, sizeChecked);
    fake2.downloads.search.mockResolvedValue([{ ...pendingItem, fileSize: 10, state: "complete" }]);
    fake2.emit({ id: 28262, state: { current: "complete" } });
    await new Promise<void>((resolve) => setTimeout(resolve, 20));
    expect(host.calls).toHaveLength(0);
    expect(misses.at(-1)?.reason).toBe("small");

    const deadHost = () => {
      const port = new FakePort((raw, p) => {
        const msg = raw as { type: string };
        if (msg.type === "hello") queueMicrotask(() => p.close());
      });
      return port as unknown as chrome.runtime.Port;
    };
    const fake3 = createBrowser(deadHost, "complete");
    await handle(download({
      id: 28263,
      url: "blob:https://shop.test/offline",
      finalUrl: "blob:https://shop.test/offline",
      filename: "/downloads/offline.zip",
      fileSize: 1_000_000,
      state: "complete",
    }), fake3.browser, undefined, { ...ALLOW_ALL, recordEngineOff: async (miss) => void engineOff.push(miss) });
    expect(engineOff).toHaveLength(1);
    expect(engineOff[0]?.name).toBe("offline.zip");
  });
});
