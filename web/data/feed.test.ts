import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { RECONNECT_MS, createFeed, frames, serve, type Message, type Scope } from "./feed.ts";
import { frame, startEngine } from "./testkit.ts";

beforeEach(() => void vi.useFakeTimers());
afterEach(() => void vi.useRealTimers());

function feedOf(version?: string, lastId?: number) {
  const sent: Message[] = [];
  const feed = createFeed({ send: (m) => sent.push(m), ...(version === undefined ? {} : { version }), ...(lastId === undefined ? {} : { lastId }) });
  const states = () => sent.filter((m) => m.t === "state").map((m) => m.state);
  return { feed, sent, states };
}

const settle = () => vi.advanceTimersByTimeAsync(0);

test("frames join pieces, read CRLF and skip comments, lines without a colon and empty data", () => {
  const parse = frames();
  expect(parse("id: 3\nev")).toEqual([]);
  expect(parse("ent: event\r\ndata: {\"a\":1}\r\n\r\n: ping\n\nbad\ndata:x\ndata: y\nid: z\nunknown: 1\n\nevent: only\n\n")).toEqual([
    { id: 3, event: "event", data: '{"a":1}' },
    { id: undefined, event: "message", data: "x\ny" },
  ]);
});

test("events and progress are passed on; old, bad and unknown frames are not", async () => {
  const engine = startEngine();
  const { feed, sent } = feedOf();
  feed.start();
  await settle();
  engine.emit(frame(1, "event", { kind: "changed", id: "a" }));
  engine.emit(frame(1, "event", { kind: "changed", id: "a" }));
  engine.emit(frame(undefined, "event", { kind: "changed" }));
  engine.emit("id: 2\nevent: event\ndata: nope\n\n");
  engine.emit(frame(3, "event", null));
  engine.emit(frame(undefined, "progress", { not: "a list" }));
  engine.emit(frame(undefined, "progress", []));
  engine.emit(frame(undefined, "other", {}));
  await settle();
  expect(sent.map((m) => m.t)).toEqual(["event", "progress"]);
  expect(engine.opened()[0]?.query).toContain("kinds=completed%2Cfailed%2Cchanged%2Cremoved%2Cmodule");
  expect(engine.opened()[0]?.lastId).toBeNull();
});

test("a lost connection is told and tried again after 5 seconds with the last number", async () => {
  const engine = startEngine();
  const { feed, sent, states } = feedOf();
  feed.start();
  feed.start();
  await settle();
  engine.emit(frame(7, "event", { kind: "changed", id: "a" }));
  engine.cut();
  await settle();
  expect(states()).toEqual(["engine_stopped"]);
  await vi.advanceTimersByTimeAsync(RECONNECT_MS - 1);
  expect(engine.opened()).toHaveLength(1);
  await vi.advanceTimersByTimeAsync(1);
  expect(engine.opened()[1]?.lastId).toBe("7");
  expect(states()).toEqual(["engine_stopped", "open"]);
  expect(sent.filter((m) => m.t === "event")).toHaveLength(1);
});

test("no answer from the engine is engine_stopped and the next try waits 5 seconds", async () => {
  const engine = startEngine();
  engine.script("down", 500);
  const { feed, states } = feedOf();
  feed.start();
  await settle();
  expect(states()).toEqual(["engine_stopped"]);
  await vi.advanceTimersByTimeAsync(RECONNECT_MS);
  expect(engine.opened()).toHaveLength(2);
  await vi.advanceTimersByTimeAsync(RECONNECT_MS);
  expect(engine.opened()).toHaveLength(3);
  expect(states()).toEqual(["engine_stopped", "open"]);
});

test("401 is signed_out, tries stop and a manual retry connects again", async () => {
  const engine = startEngine();
  engine.script(401);
  const { feed, states } = feedOf();
  feed.start();
  await settle();
  await vi.advanceTimersByTimeAsync(RECONNECT_MS * 2);
  expect(engine.opened()).toHaveLength(1);
  expect(states()).toEqual(["signed_out"]);
  feed.retry();
  await settle();
  expect(engine.opened()).toHaveLength(2);
  expect(states()).toEqual(["signed_out", "open"]);
});

test("retry wakes a waiting feed at once", async () => {
  const engine = startEngine();
  engine.script("down");
  const { feed } = feedOf();
  feed.start();
  await settle();
  feed.retry();
  await settle();
  expect(engine.opened()).toHaveLength(2);
});

test("410 forgets the number, connects at once and asks for a reload when it is open", async () => {
  const engine = startEngine();
  engine.script(410);
  const { feed, sent, states } = feedOf(undefined, 5);
  feed.start();
  await settle();
  expect(engine.opened().map((c) => c.lastId)).toEqual(["5", null]);
  expect(sent.map((m) => m.t)).toEqual(["reload"]);
  expect(states()).toEqual([]);
});

test("a different build version stops the feed; the same version connects", async () => {
  const engine = startEngine();
  engine.setVersion("2.0.0");
  const { feed, states } = feedOf("1.0.0");
  feed.start();
  await settle();
  expect(states()).toEqual(["other_version"]);
  expect(engine.opened()).toHaveLength(0);
  engine.setVersion("1.0.0");
  feed.retry();
  await settle();
  expect(states()).toEqual(["other_version", "open"]);
});

test("a 401 on capabilities is signed_out and a plain failure there lets the feed go on", async () => {
  const engine = startEngine();
  engine.setCapabilities(401);
  const { feed, states } = feedOf("1.0.0");
  feed.start();
  await settle();
  expect(states()).toEqual(["signed_out"]);
  vi.stubGlobal("fetch", async (r: Request) => (r.url.includes("capabilities") ? new Response("x", { status: 500 }) : new Response(new ReadableStream(), { status: 200 })));
  feed.retry();
  await settle();
  expect(states()).toEqual(["signed_out", "open"]);
});

test("an empty body is no stream", async () => {
  vi.stubGlobal("fetch", async () => new Response(null, { status: 200 }));
  const { feed, states } = feedOf();
  feed.start();
  await settle();
  expect(states()).toEqual(["engine_stopped"]);
});

test("the worker gives every tab a port, answers hello with the state and routes retry", async () => {
  const engine = startEngine();
  const scope: Scope = { onconnect: null };
  serve(scope);
  const make = () => {
    const posted: Message[] = [];
    const port = { postMessage: (m: Message) => void posted.push(m), onmessage: null as ((e: MessageEvent) => void) | null, start: vi.fn() };
    scope.onconnect?.({ ports: [port as unknown as MessagePort] });
    return { port, posted };
  };
  const one = make();
  const two = make();
  await settle();
  expect(engine.opened()).toHaveLength(1);
  one.port.onmessage?.({ data: { t: "hello" } } as MessageEvent);
  expect(one.posted).toEqual([{ t: "state", state: "open" }]);
  engine.cut();
  await settle();
  expect(two.posted).toEqual([{ t: "state", state: "engine_stopped" }]);
  two.port.onmessage?.({ data: { t: "retry" } } as MessageEvent);
  await settle();
  expect(engine.opened()).toHaveLength(2);
  expect(one.port.start).toHaveBeenCalled();
});
