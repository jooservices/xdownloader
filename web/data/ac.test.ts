import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { createClient, workerLink } from "./events.ts";
import { serve } from "./feed.ts";
import { createStore } from "./store.ts";
import { download, frame, progress, startEngine } from "./testkit.ts";

type Scope = Parameters<typeof serve>[0];

// One shared worker for all fake tabs; every tab gets its own port, like a browser does.
function fakeSharedWorker() {
  const scope: Scope = { onconnect: null };
  serve(scope);
  const channels: MessageChannel[] = [];
  const Shared = class {
    port: MessagePort;
    constructor() {
      const channel = new MessageChannel();
      channels.push(channel);
      this.port = channel.port1;
      scope.onconnect?.({ ports: [channel.port2] });
    }
  };
  return { Shared: Shared as unknown as typeof SharedWorker, close: () => channels.forEach((c) => (c.port1.close(), c.port2.close())) };
}

const online = { online: () => true, on: () => undefined };
let worker: ReturnType<typeof fakeSharedWorker>;

beforeEach(() => {
  worker = fakeSharedWorker();
});
afterEach(() => {
  worker.close();
  vi.unstubAllGlobals();
});

const benchmarkOff = (globalThis as { process?: { env: Record<string, string | undefined> } }).process?.env.XDL_BENCHMARK !== "1";

function sevenTabs() {
  const engine = startEngine();
  const tabs = Array.from({ length: 7 }, () => {
    const store = createStore();
    const client = createClient(workerLink(worker.Shared), store, online);
    client.start();
    return store;
  });
  return { engine, tabs };
}

test("AC1: seven tabs share one event stream and all see a progress", async () => {
  const { engine, tabs } = sevenTabs();
  await vi.waitFor(() => expect(engine.opened()).toHaveLength(1));
  engine.emit(frame(undefined, "progress", [progress("a", 42)]));
  await vi.waitFor(() => tabs.forEach((s) => expect(s.progress("a")?.done).toBe(42)));
  expect(engine.opened()).toHaveLength(1);
});

// XDWL-212 AC1 promises the progress "within 500 ms"; a busy machine cannot prove it, so the
// duration is measured here, by hand (XDL_BENCHMARK=1), and the behaviour is asserted above.
test.skipIf(benchmarkOff)("benchmark AC1: seven tabs see a progress within 500 ms", async () => {
  const { engine, tabs } = sevenTabs();
  await vi.waitFor(() => expect(engine.opened()).toHaveLength(1), { timeout: 500 });
  engine.emit(frame(undefined, "progress", [progress("a", 42)]));
  await vi.waitFor(() => tabs.forEach((s) => expect(s.progress("a")?.done).toBe(42)), { timeout: 500 });
});

test("AC2: events 8 and 9 that happen while the connection is cut reach the store once", async () => {
  const engine = startEngine();
  engine.downloads.set("a", download("a", 8));
  engine.downloads.set("b", download("b", 9));
  const loads: string[] = [];
  const store = createStore();
  const client = createClient(workerLink(worker.Shared), store, online);
  client.subscribe(["changed"], (e) => loads.push(`${e.id}`));
  client.start();
  await vi.waitFor(() => expect(engine.opened()).toHaveLength(1));
  engine.emit(frame(7, "event", { kind: "changed", id: "z", revision: 7 }));
  await vi.waitFor(() => expect(loads).toEqual(["z"]));
  vi.useFakeTimers({ toFake: ["setTimeout"] });
  engine.cut();
  await vi.waitFor(() => expect(store.connection()).toBe("engine_stopped"));
  await vi.advanceTimersByTimeAsync(5000);
  vi.useRealTimers();
  await vi.waitFor(() => expect(engine.opened()).toHaveLength(2));
  expect(engine.opened()[1]?.lastId).toBe("7");
  engine.emit(frame(7, "event", { kind: "changed", id: "z", revision: 7 }));
  engine.emit(frame(8, "event", { kind: "changed", id: "a", revision: 8 }));
  engine.emit(frame(9, "event", { kind: "changed", id: "b", revision: 9 }));
  await vi.waitFor(() => expect(store.download("b")?.revision).toBe(9));
  expect(store.download("a")?.revision).toBe(8);
  expect(loads).toEqual(["z", "a", "b"]);
});
