import { afterEach, describe, expect, it, vi } from "vitest";
import { PROTOCOL_VERSION, createBridge } from "../bridge/port.ts";
import { ENGINE_ORIGIN, SKIP_KEY, type Caller, type SessionArea } from "./notice.ts";
import { installCaught, type HostWire, type LiveDeps, type LivePort } from "./live.ts";

afterEach(() => {
  vi.useRealTimers();
});

class Port implements LivePort {
  sent: HostWire[] = [];
  private readonly messages: Array<(message: unknown) => void | Promise<void>> = [];
  private readonly ends: Array<() => void> = [];

  constructor(
    readonly name: string,
    readonly sender?: { tab?: { id?: number } },
  ) {}

  postMessage(message: HostWire): void {
    this.sent.push(message);
  }

  onMessage = {
    addListener: (callback: (message: unknown) => void | Promise<void>): void => {
      this.messages.push(callback);
    },
  };

  onDisconnect = {
    addListener: (callback: () => void): void => {
      this.ends.push(callback);
    },
  };

  receive(message: unknown): Promise<void> {
    return this.deliver(this.messages, message);
  }

  disconnect(): void {
    for (const callback of this.ends) callback();
  }

  private async deliver(callbacks: Array<(message: unknown) => void | Promise<void>>, message: unknown): Promise<void> {
    for (const callback of callbacks) await callback(message);
  }
}

class Hub {
  private listener: ((port: LivePort) => void) | null = null;

  addListener(listener: (port: LivePort) => void): void {
    this.listener = listener;
  }

  connect(port: LivePort): void {
    if (this.listener === null) return;
    this.listener(port);
  }
}

function memory(initial: Record<string, unknown> = {}): SessionArea & { data: Record<string, unknown> } {
  const data: Record<string, unknown> = { ...initial };
  return {
    data,
    async get(keys) {
      const list = Array.isArray(keys) ? keys : [keys ?? ""];
      const found: Record<string, unknown> = {};
      for (const key of list) {
        if (key in data) found[key] = data[key];
      }
      return found;
    },
    async set(items) {
      Object.assign(data, items);
    },
  };
}

function shows(port: Port): HostWire[] {
  return port.sent.filter((message) => message.type === "show");
}

interface Rig {
  live: ReturnType<typeof installCaught>;
  hub: Hub;
  calls: string[];
  opened: string[];
  downloaded: string[];
  gates: Array<() => void>;
  area: SessionArea | undefined;
  setActive(next: () => Promise<Array<{ id?: number }>>): void;
  release(): void;
}

function rig(
  area: SessionArea | undefined,
  call?: Caller["call"],
  engineOrigin: () => string | undefined = () => undefined,
  extra: Partial<LiveDeps> = {},
): Rig {
  const hub = new Hub();
  const calls: string[] = [];
  const opened: string[] = [];
  const downloaded: string[] = [];
  const gates: Array<() => void> = [];
  let active = (): Promise<Array<{ id?: number }>> => Promise.resolve([{ id: 1 }]);
  const deps: LiveDeps = {
    call:
      call ??
      (async (method, path) => {
        calls.push(`${method} ${path}`);
        if (path.startsWith("/captures/")) return { download_id: "dl_1" };
        if (method === "GET" && path.startsWith("/downloads/")) {
          return { id: "dl_1", name: "a.zip", size: 4, url: "https://files.example/a.zip", revision: 2 };
        }
        if (path === "/health") return { status: "ok" };
        if (method === "DELETE") return undefined;
        throw new Error(`${method} ${path}`);
      }),
    engineOrigin,
    session: () => area,
    download: async (link) => {
      downloaded.push(link);
      return 3;
    },
    open: (url) => {
      opened.push(url);
    },
    activeTab: () => active(),
    onConnect: hub,
    now: () => 1_000,
    wait: () =>
      new Promise((resolve) => {
        gates.push(resolve);
      }),
    ...extra,
  };
  return {
    live: installCaught(deps),
    hub,
    calls,
    opened,
    downloaded,
    gates,
    area,
    setActive(next) {
      active = next;
    },
    release() {
      const done = gates.shift();
      if (done !== undefined) done();
    },
  };
}

const item = {
  id: 7,
  url: "https://files.example/a.zip",
  filename: "a.zip",
  fileSize: 4,
  referrer: "https://files.example/folder?x=1",
};

async function confirmed(box: Rig, page: Port): Promise<void> {
  await page.receive({ type: "ready", href: "https://files.example/folder?x=1" });
  await box.live.accept(item, async () => "confirmed");
}

describe("notice wiring", () => {
  it("ignores ports that are not the caught notice", () => {
    const box = rig(memory());
    box.hub.connect(new Port("popup", { tab: { id: 1 } }));
    box.hub.connect(new Port("caught"));
    box.hub.connect(new Port("caught", {}));
    box.hub.connect(new Port("caught", { tab: {} }));
    expect(box.calls).toEqual([]);
  });

  it("shows a confirmed download on the tab that started it", async () => {
    const box = rig(memory({ "handoff:7": { captureId: "cap_1" } }));
    const page = new Port("caught", { tab: { id: 4 } });
    const other = new Port("caught", { tab: { id: 1 } });
    box.hub.connect(page);
    box.hub.connect(other);
    await other.receive({ type: "ready", href: "https://other.example/" });
    await confirmed(box, page);
    expect(shows(page)).toHaveLength(1);
    expect(shows(other)).toHaveLength(0);
    expect(box.calls.some((line) => line.startsWith("GET /captures/"))).toBe(true);
    page.disconnect();
    other.disconnect();
    box.release();
  });

  it("routes cookie permission help to the page that started the download", async () => {
    const box = rig(memory());
    const page = new Port("caught", { tab: { id: 4 } });
    box.hub.connect(page);
    await page.receive({ type: "ready", href: item.referrer });

    await box.live.cookieHelp(item);

    expect(page.sent).toContainEqual({ type: "cookie-help" });
    page.disconnect();
    box.release();
  });

  it("does nothing when cookie help has no connected page", async () => {
    const box = rig(memory());
    await box.live.cookieHelp(item);
    await box.live.cookieHelp({ ...item, referrer: undefined });
    box.setActive(async () => []);
    await box.live.cookieHelp({ ...item, referrer: "" });
    box.release();
  });

  it("does not count or offer a download the user sent back to the browser", async () => {
    const area = memory({ [SKIP_KEY]: ["https://files.example/a.zip"] });
    const box = rig(area);
    const handle = vi.fn(async () => "confirmed");
    await box.live.accept({ id: 1, url: "https://other", finalUrl: "https://files.example/a.zip" }, handle);
    expect(handle).not.toHaveBeenCalled();
    expect(area.data[SKIP_KEY]).toEqual([]);
  });

  it("stays quiet when the handoff is not confirmed or the record is missing", async () => {
    const box = rig(memory());
    const page = new Port("caught", { tab: { id: 1 } });
    box.hub.connect(page);
    await page.receive({ type: "ready", href: "https://files.example/a" });
    await box.live.accept(item, async () => "returned");
    await box.live.accept(item, async () => "confirmed");
    expect(shows(page)).toHaveLength(0);
  });

  it("counts the download when session storage does not answer", async () => {
    vi.useFakeTimers();
    const hub = new Hub();
    const live = installCaught({
      call: async () => undefined,
      engineOrigin: () => undefined,
      session: () => ({
        get: () => new Promise(() => undefined),
        set: async () => undefined,
      }),
      download: async () => 1,
      open: () => undefined,
      activeTab: async () => [{ id: 1 }],
      onConnect: hub,
      now: () => 0,
      wait: () => new Promise(() => undefined),
    });
    const handle = vi.fn(async () => "returned");
    const pending = live.accept({ id: 1, url: "https://files.example/a.zip" }, handle);
    await vi.advanceTimersByTimeAsync(1_500);
    await pending;
    expect(handle).toHaveBeenCalledOnce();
  });

  it("still runs the handoff when session storage is missing", async () => {
    const box = rig(undefined);
    const handle = vi.fn(async () => "confirmed");
    await box.live.accept(item, handle);
    expect(handle).toHaveBeenCalledOnce();
    expect(box.calls).toEqual([]);
  });

  it("uses the active tab when the referrer is not one of the open pages", async () => {
    const box = rig(memory({ "handoff:7": { captureId: "cap_1" } }));
    const page = new Port("caught", { tab: { id: 1 } });
    box.hub.connect(page);
    await page.receive({ type: "ready", href: "https://other.example/" });
    await box.live.accept({ id: 7, url: "https://files.example/a.zip" }, async () => "confirmed");
    expect(shows(page)).toHaveLength(1);
    page.disconnect();
    box.release();
  });

  it("drops the notice when no tab can be chosen", async () => {
    const area = memory({ "handoff:7": { captureId: "cap_1" } });
    const box = rig(area);
    box.setActive(async () => []);
    await box.live.accept(item, async () => "confirmed");
    box.setActive(async () => [{}]);
    await box.live.accept(item, async () => "confirmed");
    box.setActive(async () => {
      throw new Error("tabs");
    });
    await box.live.accept({ ...item, referrer: "https://missing.example/" }, async () => "confirmed");
    expect(box.opened).toEqual([]);
  });

  it("still shows on a matching page when the active tab cannot be read", async () => {
    const box = rig(memory({ "handoff:7": { captureId: "cap_1" } }));
    box.setActive(async () => {
      throw new Error("tabs");
    });
    const page = new Port("caught", { tab: { id: 4 } });
    box.hub.connect(page);
    await confirmed(box, page);
    expect(shows(page)).toHaveLength(1);
    page.disconnect();
    box.release();
  });

  it("keeps the notice until the page says it is ready", async () => {
    const box = rig(memory({ "handoff:7": { captureId: "cap_1" } }));
    await box.live.accept({ id: 7, url: "https://files.example/a.zip" }, async () => "confirmed");
    const page = new Port("caught", { tab: { id: 1 } });
    box.hub.connect(page);
    await page.receive({ type: "ready", href: "https://files.example/a.zip" });
    expect(shows(page)).toHaveLength(1);
    expect(page.sent.some((message) => message.type === "health" && message.unreachable === false)).toBe(true);
    page.disconnect();
    box.release();
  });

  it("opens the download in the Web UI and ignores a message it does not understand", async () => {
    const box = rig(memory());
    const page = new Port("caught", { tab: { id: 1 } });
    box.hub.connect(page);
    await page.receive(null);
    await page.receive("no");
    await page.receive({ type: "ready" });
    await page.receive({ type: "view", downloadId: 4 });
    await page.receive({ type: "nope" });
    await page.receive({ type: "view", downloadId: "a/b" });
    await page.receive({ type: "view", downloadId: "" });
    expect(box.opened).toEqual([`${ENGINE_ORIGIN}/downloads/a%2Fb/overview`, `${ENGINE_ORIGIN}/downloads`]);
  });

  it("AC1 opens the download on the port reported by the bridge", async () => {
    const messages: Array<(message: unknown) => void> = [];
    const bridge = createBridge(() => ({
      postMessage: () => undefined,
      onMessage: {
        addListener: (callback) => messages.push((message) => callback(message as never)),
      },
      onDisconnect: { addListener: () => undefined },
    }));
    bridge.listen([], () => undefined);
    messages[0]?.({ type: "hello", version: PROTOCOL_VERSION, engine: "0.1.0", port: 17485 });
    const box = rig(memory(), undefined, () => bridge.engineOrigin());
    const page = new Port("caught", { tab: { id: 1 } });
    box.hub.connect(page);
    await page.receive({ type: "view", downloadId: "dl_1" });
    expect(box.opened).toEqual(["http://127.0.0.1:17485/downloads/dl_1/overview"]);
  });

  it("AC2 asks the browser to download before the engine deletes the file", async () => {
    const area = memory({ "handoff:7": { captureId: "cap_1" } });
    const box = rig(area);
    const page = new Port("caught", { tab: { id: 4 } });
    box.hub.connect(page);
    await confirmed(box, page);
    await page.receive({ type: "browser", downloadId: "dl_1" });
    expect(box.downloaded).toEqual(["https://files.example/a.zip"]);
    expect(area.data[SKIP_KEY]).toEqual(["https://files.example/a.zip"]);
    expect(page.sent.some((message) => message.type === "hide" && message.downloadId === "dl_1")).toBe(true);
    page.disconnect();
    box.release();
  });

  it("tells onBrowserChosen the link when the user picks the browser", async () => {
    const chosen: string[] = [];
    const box = rig(memory({ "handoff:7": { captureId: "cap_1" } }), undefined, () => undefined, { onBrowserChosen: (link) => void chosen.push(link) });
    const page = new Port("caught", { tab: { id: 4 } });
    box.hub.connect(page);
    await confirmed(box, page);
    await page.receive({ type: "browser", downloadId: "dl_1" });
    expect(chosen).toEqual(["https://files.example/a.zip"]);
    page.disconnect();
    box.release();
  });

  it("does not start a second browser download while the first hand-back is in progress", async () => {
    let releaseDownload: (id: number) => void = () => undefined;
    let downloads = 0;
    const box = rig(memory({ "handoff:7": { captureId: "cap_1" } }), async (method, path) => {
      if (path.startsWith("/captures/")) return { download_id: "dl_1" };
      if (method === "GET" && path.startsWith("/downloads/")) {
        return { id: "dl_1", name: "a.zip", size: 4, url: "https://files.example/a.zip", revision: 2 };
      }
      if (method === "DELETE") return undefined;
      return { status: "ok" };
    });
    box.live = installCaught({
      call: async (method, path) => {
        if (path.startsWith("/captures/")) return { download_id: "dl_1" };
        if (method === "GET") return { id: "dl_1", name: "a.zip", size: 4, url: "https://files.example/a.zip", revision: 2 };
        return undefined;
      },
      engineOrigin: () => undefined,
      session: () => memory({ "handoff:7": { captureId: "cap_1" }, [SKIP_KEY]: [] }),
      download: () => {
        downloads += 1;
        return new Promise((resolve) => {
          releaseDownload = resolve;
        });
      },
      open: () => undefined,
      activeTab: async () => [{ id: 4 }],
      onConnect: box.hub,
      now: () => 1_000,
      wait: () => new Promise(() => undefined),
    });
    const page = new Port("caught", { tab: { id: 4 } });
    box.hub.connect(page);
    await page.receive({ type: "ready", href: item.referrer });
    await box.live.accept(item, async () => "confirmed");
    const first = page.receive({ type: "browser", downloadId: "dl_1" });
    await vi.waitFor(() => expect(downloads).toBe(1));
    await page.receive({ type: "browser", downloadId: "dl_1" });
    expect(downloads).toBe(1);
    releaseDownload(9);
    await first;
  });

  it("retries the delete without downloading the file a second time", async () => {
    let deletes = 0;
    const area = memory({ "handoff:7": { captureId: "cap_1" } });
    const box = rig(area, async (method, path) => {
      if (path.startsWith("/captures/")) return { download_id: "dl_1" };
      if (method === "GET" && path.startsWith("/downloads/dl_1")) {
        return { id: "dl_1", name: "a.zip", size: 4, url: "https://files.example/a.zip", revision: deletes === 0 ? 2 : 9 };
      }
      if (method === "DELETE") {
        deletes += 1;
        throw new Error("revision.old");
      }
      return { status: "ok" };
    });
    const page = new Port("caught", { tab: { id: 4 } });
    box.hub.connect(page);
    await confirmed(box, page);
    await page.receive({ type: "browser", downloadId: "dl_1" });
    await page.receive({ type: "browser", downloadId: "dl_1" });
    expect(box.downloaded).toHaveLength(1);
    expect(deletes).toBeGreaterThan(1);
    expect(page.sent.some((message) => message.type === "hide")).toBe(false);
    page.disconnect();
    box.release();
  });

  it("does not download when the hand cannot be saved or there is nothing to delete", async () => {
    const area = memory({ "handoff:7": { captureId: "cap_1" } });
    const box = rig(area, async (method, path) => {
      if (path.startsWith("/captures/")) return { download_id: "dl_1" };
      if (method === "GET") return { id: 1 };
      throw new Error("down");
    });
    const page = new Port("caught", { tab: { id: 4 } });
    box.hub.connect(page);
    await confirmed(box, page);
    await page.receive({ type: "browser", downloadId: "dl_1" });
    expect(box.downloaded).toEqual([]);
    page.disconnect();
    box.release();
    area.set = () => Promise.reject(new Error("full"));
    const saved = rig(area);
    const ready = new Port("caught", { tab: { id: 4 } });
    saved.hub.connect(ready);
    await ready.receive({ type: "ready", href: item.referrer });
    await saved.live.accept(item, async () => "confirmed");
    await ready.receive({ type: "browser", downloadId: "dl_1" });
    expect(saved.downloaded).toEqual([]);
    ready.disconnect();
    saved.release();
  });

  it("does nothing on hand-back when session storage disappears", async () => {
    const area = memory({ "handoff:7": { captureId: "cap_1" } });
    let open = true;
    const box = rig(area);
    box.live = installCaught({
      call: async (method, path) => {
        if (path.startsWith("/captures/")) return { download_id: "dl_1" };
        if (method === "GET") return { id: "dl_1", name: "a.zip", size: 4, url: "https://files.example/a.zip", revision: 2 };
        return undefined;
      },
      engineOrigin: () => undefined,
      session: () => (open ? area : undefined),
      download: async () => 1,
      open: () => undefined,
      activeTab: async () => [{ id: 4 }],
      onConnect: box.hub,
      now: () => 1_000,
      wait: () => new Promise(() => undefined),
    });
    const page = new Port("caught", { tab: { id: 4 } });
    box.hub.connect(page);
    await page.receive({ type: "ready", href: item.referrer });
    await box.live.accept(item, async () => "confirmed");
    open = false;
    await page.receive({ type: "browser", downloadId: "missing" });
    await page.receive({ type: "browser", downloadId: "dl_1" });
    expect(page.sent.some((message) => message.type === "hide")).toBe(false);
  });

  it("resumes a confirmed handoff onto the active tab", async () => {
    const box = rig(memory({ "handoff:7": { captureId: "cap_1" } }));
    const page = new Port("caught", { tab: { id: 1 } });
    box.hub.connect(page);
    await page.receive({ type: "ready", href: "https://other.example/" });
    await box.live.afterResume([8, 7]);
    expect(shows(page)).toHaveLength(1);
    page.disconnect();
    box.release();
  });

  it("stops the health loop when the page goes away and does not start a second one", async () => {
    const box = rig(memory({ "handoff:7": { captureId: "cap_1" }, "handoff:8": { captureId: "cap_1" } }));
    const page = new Port("caught", { tab: { id: 4 } });
    box.hub.connect(page);
    await confirmed(box, page);
    const health = box.calls.filter((line) => line === "GET /health").length;
    await box.live.accept({ ...item, id: 8 }, async () => "confirmed");
    expect(box.calls.filter((line) => line === "GET /health")).toHaveLength(health);
    page.disconnect();
    box.release();
    await Promise.resolve();
    expect(box.calls.filter((line) => line === "GET /health")).toHaveLength(health);
  });

  it("does not arm health when the page is gone before the loop starts", async () => {
    const box = rig(memory({ "handoff:7": { captureId: "cap_1" } }));
    const page = new Port("caught", { tab: { id: 4 } });
    page.postMessage = (message) => {
      page.sent.push(message);
      if (message.type === "show") page.disconnect();
    };
    box.hub.connect(page);
    await confirmed(box, page);
    expect(box.calls.some((line) => line === "GET /health")).toBe(false);
  });

  it("stops probing when the outage message itself closes the page", async () => {
    const box = rig(memory({ "handoff:7": { captureId: "cap_1" } }));
    const page = new Port("caught", { tab: { id: 4 } });
    page.postMessage = (message) => {
      page.sent.push(message);
      if (message.type === "health") page.disconnect();
    };
    box.hub.connect(page);
    await confirmed(box, page);
    expect(page.sent.some((message) => message.type === "health")).toBe(true);
    expect(box.gates).toHaveLength(0);
  });

  it("AC3 tells the page when a health probe stays silent for five seconds", async () => {
    vi.useFakeTimers();
    vi.setSystemTime(0);
    const area = memory({ "handoff:7": { captureId: "cap_1" } });
    const hub = new Hub();
    const live = installCaught({
      call: (method, path) => {
        if (path === "/health") return new Promise(() => undefined);
        if (path.startsWith("/captures/")) return Promise.resolve({ download_id: "dl_1" });
        if (method === "GET") {
          return Promise.resolve({ id: "dl_1", name: "a.zip", size: 4, url: "https://files.example/a.zip", revision: 2 });
        }
        return Promise.resolve(undefined);
      },
      engineOrigin: () => undefined,
      session: () => area,
      download: async () => 1,
      open: () => undefined,
      activeTab: async () => [{ id: 4 }],
      onConnect: hub,
      now: () => 0,
      wait: () => new Promise(() => undefined),
    });
    const page = new Port("caught", { tab: { id: 4 } });
    hub.connect(page);
    await page.receive({ type: "ready", href: item.referrer });
    await live.accept(item, async () => "confirmed");
    await vi.advanceTimersByTimeAsync(5_000);
    expect(page.sent.some((message) => message.type === "health" && message.unreachable)).toBe(true);
    const late = new Port("caught", { tab: { id: 4 } });
    hub.connect(late);
    await late.receive({ type: "ready", href: "https://other.example/" });
    expect(late.sent.some((message) => message.type === "health" && message.unreachable)).toBe(true);
  });

  it("probes again while the notice is still on the page", async () => {
    const box = rig(memory({ "handoff:7": { captureId: "cap_1" } }));
    const page = new Port("caught", { tab: { id: 4 } });
    box.hub.connect(page);
    await confirmed(box, page);
    await vi.waitFor(() => expect(box.gates).toHaveLength(1));
    box.release();
    await vi.waitFor(() => expect(box.calls.filter((line) => line === "GET /health").length).toBeGreaterThan(1));
    page.disconnect();
    box.release();
  });

  it("keeps each tab's notice when another page connects or leaves", async () => {
    const area = memory({ "handoff:7": { captureId: "cap_7" }, "handoff:8": { captureId: "cap_8" } });
    const box = rig(area, async (method, path) => {
      if (path === "/captures/cap_7") return { download_id: "dl_7" };
      if (path === "/captures/cap_8") return { download_id: "dl_8" };
      if (method === "GET" && path.includes("dl_7")) {
        return { id: "dl_7", name: "a.zip", size: 4, url: "https://files.example/a.zip", revision: 2 };
      }
      if (method === "GET" && path.includes("dl_8")) {
        return { id: "dl_8", name: "b.zip", size: 4, url: "https://other.example/b.zip", revision: 2 };
      }
      if (path === "/health") return { status: "ok" };
      return undefined;
    });
    const other = new Port("caught", { tab: { id: 1 } });
    const home = new Port("caught", { tab: { id: 4 } });
    box.setActive(async () => [{ id: 4 }]);
    box.hub.connect(other);
    box.hub.connect(home);
    await box.live.accept(item, async () => "confirmed");
    await other.receive({ type: "ready", href: "https://other.example/" });
    expect(shows(other)).toHaveLength(0);
    await home.receive({ type: "ready", href: item.referrer ?? "" });
    expect(shows(home)).toHaveLength(1);
    await box.live.accept({ ...item, id: 8, referrer: "https://other.example/" }, async () => "confirmed");
    expect(shows(other)).toHaveLength(1);
    home.disconnect();
    expect(shows(other)).toHaveLength(1);
    other.disconnect();
    box.release();
  });

  it("shows a notice that has no engine download yet", async () => {
    const box = rig(memory({ "handoff:7": { captureId: "cap_1" } }), async (method, path) => {
      if (path.startsWith("/captures/")) return {};
      if (path === "/health") return { status: "ok" };
      throw new Error(`${method} ${path}`);
    });
    const page = new Port("caught", { tab: { id: 4 } });
    box.hub.connect(page);
    await confirmed(box, page);
    const message = shows(page)[0];
    expect(message?.type === "show" ? message.notice.downloadId : "missing").toBe("");
    page.disconnect();
    box.release();
  });

  it("forgets the skip when the browser refuses the download", async () => {
    const area = memory({ "handoff:7": { captureId: "cap_1" } });
    const hub = new Hub();
    const live = installCaught({
      call: async (method, path) => {
        if (path.startsWith("/captures/")) return { download_id: "dl_1" };
        if (method === "GET") return { id: "dl_1", name: "a.zip", size: 4, url: "https://files.example/a.zip", revision: 2 };
        return undefined;
      },
      engineOrigin: () => undefined,
      session: () => area,
      download: async () => {
        throw new Error("blocked");
      },
      open: () => undefined,
      activeTab: async () => [{ id: 4 }],
      onConnect: hub,
      now: () => 1_000,
      wait: () => new Promise(() => undefined),
    });
    const page = new Port("caught", { tab: { id: 4 } });
    hub.connect(page);
    await page.receive({ type: "ready", href: item.referrer });
    await live.accept(item, async () => "confirmed");
    await page.receive({ type: "browser", downloadId: "dl_1" });
    expect(area.data[SKIP_KEY]).toEqual([]);
    expect(page.sent.some((message) => message.type === "hide")).toBe(false);
  });

  it("still deletes when the page disconnects before the hide message", async () => {
    const area = memory({ "handoff:7": { captureId: "cap_1" } });
    const hub = new Hub();
    const downloaded: string[] = [];
    const gates: Array<() => void> = [];
    const page = new Port("caught", { tab: { id: 4 } });
    const live = installCaught({
      call: async (method, path) => {
        if (path.startsWith("/captures/")) return { download_id: "dl_1" };
        if (method === "GET") return { id: "dl_1", name: "a.zip", size: 4, url: "https://files.example/a.zip", revision: 2 };
        return undefined;
      },
      engineOrigin: () => undefined,
      session: () => area,
      download: async (link) => {
        downloaded.push(link);
        page.disconnect();
        return 3;
      },
      open: () => undefined,
      activeTab: async () => [{ id: 4 }],
      onConnect: hub,
      now: () => 1_000,
      wait: () =>
        new Promise((resolve) => {
          gates.push(resolve);
        }),
    });
    hub.connect(page);
    await page.receive({ type: "ready", href: item.referrer });
    await live.accept(item, async () => "confirmed");
    await page.receive({ type: "browser", downloadId: "dl_1" });
    expect(downloaded).toEqual(["https://files.example/a.zip"]);
    gates.shift()?.();
  });

  it("forwards bypass modifier clicks to onBypass", async () => {
    const hub = new Hub();
    const seen: unknown[] = [];
    installCaught({
      call: async () => undefined as never,
      engineOrigin: () => undefined,
      session: () => undefined,
      download: async () => 1,
      open: () => undefined,
      activeTab: async () => [],
      onConnect: hub,
      onBypass: (keys) => void seen.push(keys),
      now: () => 1_000,
      wait: () => new Promise(() => undefined),
    });
    const page = new Port("caught", { tab: { id: 9 } });
    hub.connect(page);
    await page.receive({ type: "bypass", alt: true, ctrl: false, shift: false });
    await page.receive({ type: "bypass", alt: "bad", ctrl: false, shift: false });
    expect(seen).toEqual([{ alt: true, ctrl: false, shift: false }]);
  });
});
