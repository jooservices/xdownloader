import { afterEach, expect, test, vi } from "vitest";
import { createClient, getClient, leaderLink, pickLink, subscribe, workerLink, type Link, type Page } from "./events.ts";
import type { Message, Up } from "./feed.ts";
import { createStore } from "./store.ts";
import { download, frame, startEngine } from "./testkit.ts";

afterEach(() => void vi.unstubAllGlobals());

type FakePort = { postMessage: ReturnType<typeof vi.fn>; onmessage: ((e: { data: unknown }) => void) | null; start: ReturnType<typeof vi.fn> };

function fakeShared() {
  const made: { url: URL; options: WorkerOptions; port: FakePort }[] = [];
  const Shared = class {
    port: FakePort = { postMessage: vi.fn(), onmessage: null, start: vi.fn() };
    constructor(url: URL, options: WorkerOptions) {
      made.push({ url, options, port: this.port });
    }
  };
  return { made, Shared: Shared as unknown as typeof SharedWorker };
}

// Tabs of one browser: every channel with the same name hears the others, never itself.
function fakeBrowser() {
  const channels: FakeChannel[] = [];
  class FakeChannel {
    onmessage: ((e: { data: unknown }) => void) | null = null;
    constructor(readonly name: string) {
      channels.push(this);
    }
    postMessage(data: unknown): void {
      channels.filter((c) => c !== this && c.name === this.name).forEach((c) => c.onmessage?.({ data }));
    }
  }
  const waiting: (() => void)[] = [];
  let taken = false;
  const locks = {
    request: ((_name: string, run: () => Promise<void>) => {
      const go = () => void run();
      if (taken) {
        waiting.push(go);
      } else {
        taken = true;
        go();
      }
      return Promise.resolve();
    }) as unknown as LockManager["request"],
  };
  return { Channel: FakeChannel as unknown as typeof BroadcastChannel, locks, handOver: () => waiting.shift()?.() };
}

function loopLink() {
  const sent: Up[] = [];
  let deliver: (m: Message) => void = () => undefined;
  const link: Link = { send: (m) => void sent.push(m), listen: (fn) => void (deliver = fn) };
  return { link, sent, deliver: (m: Message) => deliver(m) };
}

function pageOf(online = true) {
  const state = { online, fn: (_: boolean) => undefined as void };
  const page: Page = { online: () => state.online, on: (fn) => void (state.fn = fn) };
  return { state, page };
}

test("workerLink opens one named module worker and speaks through its port", () => {
  const { made, Shared } = fakeShared();
  const link = workerLink(Shared);
  const got: Message[] = [];
  link.listen((m) => got.push(m));
  const port = made[0]?.port;
  port?.onmessage?.({ data: { t: "reload" } });
  link.send({ t: "hello" });
  expect(got).toEqual([{ t: "reload" }]);
  expect(port?.start).toHaveBeenCalled();
  expect(port?.postMessage).toHaveBeenCalledWith({ t: "hello" });
  expect(made[0]?.options).toEqual({ type: "module", name: "xd-events" });
  expect(made[0]?.url.pathname.replaceAll("\\", "/")).toMatch(/events\.worker\.ts$/);
});

test("pickLink takes the shared worker when there is one, else the leader channel", () => {
  const { made, Shared } = fakeShared();
  const env = fakeBrowser();
  const nav = { locks: env.locks };
  pickLink({ SharedWorker: Shared, BroadcastChannel: env.Channel, navigator: nav });
  expect(made).toHaveLength(1);
  const { link } = { link: pickLink({ BroadcastChannel: env.Channel, navigator: nav }) };
  expect(made).toHaveLength(1);
  expect(link.send).toBeTypeOf("function");
});

test("seven tabs without a shared worker: one leader reads, everybody hears", async () => {
  const engine = startEngine();
  const env = fakeBrowser();
  const tabs = Array.from({ length: 7 }, () => {
    const store = createStore();
    const client = createClient(leaderLink({ Channel: env.Channel, locks: env.locks }), store, pageOf().page);
    client.start();
    return store;
  });
  await vi.waitFor(() => expect(engine.opened()).toHaveLength(1));
  engine.emit(frame(undefined, "progress", [{ id: "a", done: 9, size: 10, bytes_per_sec: 1, left_seconds: 1 }]));
  await vi.waitFor(() => tabs.forEach((s) => expect(s.progress("a")?.done).toBe(9)));
  expect(engine.opened()).toHaveLength(1);
});

test("a follower can ask the leader to retry, and a new tab gets the state", async () => {
  const engine = startEngine();
  engine.script("down");
  const env = fakeBrowser();
  const leader = leaderLink({ Channel: env.Channel, locks: env.locks });
  const follower = leaderLink({ Channel: env.Channel, locks: env.locks });
  const heard: Message[] = [];
  leader.listen(() => undefined);
  follower.listen((m) => heard.push(m));
  await vi.waitFor(() => expect(heard).toContainEqual({ t: "state", state: "engine_stopped" }));
  follower.send({ t: "hello" });
  expect(heard.filter((m) => m.t === "state")).toHaveLength(2);
  follower.send({ t: "retry" });
  await vi.waitFor(() => expect(engine.opened()).toHaveLength(2));
  leader.send({ t: "retry" });
  await vi.waitFor(() => expect(engine.opened()).toHaveLength(2));
  leader.send({ t: "hello" });
});

test("a new leader asks only for what the tab has not seen", async () => {
  const engine = startEngine();
  const env = fakeBrowser();
  const first = leaderLink({ Channel: env.Channel, locks: env.locks });
  const second = leaderLink({ Channel: env.Channel, locks: env.locks });
  second.listen(() => undefined);
  first.listen(() => undefined);
  await vi.waitFor(() => expect(engine.opened()).toHaveLength(1));
  engine.emit(frame(4, "event", { kind: "module" }));
  await vi.waitFor(() => expect(engine.opened()).toHaveLength(1));
  await new Promise((r) => setTimeout(r, 20));
  env.handOver();
  await vi.waitFor(() => expect(engine.opened()).toHaveLength(2));
  expect(engine.opened()[1]?.lastId).toBe("4");
});

test("a client tells subscribers by kind and keeps the store current", async () => {
  const engine = startEngine();
  engine.downloads.set("a", download("a", 3));
  const { link, sent, deliver } = loopLink();
  const store = createStore();
  const { page } = pageOf();
  const client = createClient(link, store, page);
  const changed = vi.fn();
  const removed = vi.fn();
  const off = client.subscribe(["changed"], changed);
  client.subscribe(["removed"], removed);
  deliver({ t: "event", id: 1, event: { kind: "changed", id: "a", revision: 3 } });
  await vi.waitFor(() => expect(store.download("a")?.revision).toBe(3));
  off();
  deliver({ t: "event", id: 2, event: { kind: "changed", id: "a", revision: 3 } });
  deliver({ t: "event", id: 3, event: { kind: "removed", id: "a" } });
  deliver({ t: "progress", items: [{ id: "a", done: 1, size: null, bytes_per_sec: 0, left_seconds: null }] });
  expect(changed).toHaveBeenCalledTimes(1);
  expect(removed).toHaveBeenCalledTimes(1);
  expect(store.progress("a")?.done).toBe(1);
  expect(sent).toEqual([]);
});

test("start says hello, reads the list once and shows the connection", async () => {
  const engine = startEngine();
  engine.pages.push([download("a")]);
  const { link, sent, deliver } = loopLink();
  const store = createStore();
  const client = createClient(link, store, pageOf().page);
  client.start();
  client.start();
  expect(sent).toEqual([{ t: "hello" }]);
  await vi.waitFor(() => expect(store.download("a")).toBeDefined());
  deliver({ t: "state", state: "signed_out" });
  expect(store.connection()).toBe("signed_out");
  engine.pages.push([download("b")]);
  deliver({ t: "reload" });
  await vi.waitFor(() => expect(store.download("b")).toBeDefined());
  client.retry();
  expect(sent).toEqual([{ t: "hello" }, { t: "retry" }]);
});

test("a browser that is offline shows offline whatever the feed says, and coming back retries", () => {
  const { link, sent, deliver } = loopLink();
  const store = createStore();
  const { page, state } = pageOf(false);
  createClient(link, store, page).start();
  expect(store.connection()).toBe("offline");
  deliver({ t: "state", state: "open" });
  expect(store.connection()).toBe("offline");
  state.online = true;
  state.fn(true);
  expect(store.connection()).toBe("open");
  state.online = false;
  state.fn(false);
  expect(store.connection()).toBe("offline");
  expect(sent).toEqual([{ t: "hello" }, { t: "retry" }]);
});

test("the shared client of the page: one client, subscribe starts it, window events change the connection", async () => {
  const engine = startEngine();
  const { made, Shared } = fakeShared();
  vi.stubGlobal("SharedWorker", Shared);
  const got = vi.fn();
  const off = subscribe(["module"], got);
  expect(getClient()).toBe(getClient());
  expect(made).toHaveLength(1);
  made[0]?.port.onmessage?.({ data: { t: "event", id: 1, event: { kind: "module", name: "x" } } });
  expect(got).toHaveBeenCalledTimes(1);
  off();
  const { store } = await import("./store.ts");
  const onLine = vi.spyOn(navigator, "onLine", "get").mockReturnValue(false);
  dispatchEvent(new Event("offline"));
  expect(store.connection()).toBe("offline");
  onLine.mockReturnValue(true);
  dispatchEvent(new Event("online"));
  expect(store.connection()).toBe("open");
  expect(engine.calls.some((c) => c.path === "/api/v1/downloads")).toBe(true);
});

test("a leader that is not listened to yet drops what it hears", async () => {
  const engine = startEngine();
  engine.script("down");
  const env = fakeBrowser();
  leaderLink({ Channel: env.Channel, locks: env.locks });
  await vi.waitFor(() => expect(engine.opened()).toHaveLength(1));
  await new Promise((r) => setTimeout(r, 20));
});
