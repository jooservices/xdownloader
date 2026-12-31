import { afterEach, describe, expect, it, vi } from "vitest";
import { BridgeError, PROTOCOL_VERSION, call, createBridge, listen, type HostPort } from "./port.ts";

type Handler<A extends unknown[]> = (...args: A) => void;

class FakePort implements HostPort {
  sent: unknown[] = [];
  private messages: Handler<[never]>[] = [];
  private closes: Handler<[]>[] = [];
  onMessage = { addListener: (callback: Handler<[never]>) => void this.messages.push(callback) };
  onDisconnect = { addListener: (callback: Handler<[]>) => void this.closes.push(callback) };
  postMessage(message: unknown): void {
    this.sent.push(message);
  }
  say(message: unknown): void {
    for (const callback of this.messages) callback(message as never);
  }
  close(): void {
    for (const callback of this.closes) callback();
  }
}

function setup() {
  const ports: FakePort[] = [];
  const bridge = createBridge(() => {
    const port = new FakePort();
    ports.push(port);
    return port;
  });
  return { bridge, ports };
}

describe("the bridge to the host", () => {
  it("says hello first and sends a call with its id", () => {
    const { bridge, ports } = setup();
    void bridge.call("GET", "/health");
    void bridge.call("POST", "/downloads", { url: "u" });
    expect(ports).toHaveLength(1);
    expect(ports[0]?.sent).toEqual([
      { type: "hello", version: PROTOCOL_VERSION },
      { type: "call", id: 1, method: "GET", path: "/health", headers: [], body: null },
      { type: "call", id: 2, method: "POST", path: "/downloads", headers: [], body: { url: "u" } },
    ]);
  });

  it("sends the headers of a call", () => {
    const { bridge, ports } = setup();
    void bridge.call("POST", "/captures", { a: 1 }, [["Idempotency-Key", "k"]]);
    expect(ports[0]?.sent[1]).toEqual({
      type: "call",
      id: 1,
      method: "POST",
      path: "/captures",
      headers: [["Idempotency-Key", "k"]],
      body: { a: 1 },
    });
  });

  it("resolves a call with the body of a 2xx reply and answers each call by its id", async () => {
    const { bridge, ports } = setup();
    const first = bridge.call<{ n: number }>("GET", "/a");
    const second = bridge.call<{ n: number }>("GET", "/b");
    ports[0]?.say({ type: "reply", id: 2, status: 201, body: { n: 2 } });
    ports[0]?.say({ type: "reply", id: 1, status: 200, body: { n: 1 } });
    expect(await first).toEqual({ n: 1 });
    expect(await second).toEqual({ n: 2 });
  });

  it("rejects with the code of a problem, or with http.<status> when it has none", async () => {
    const { bridge, ports } = setup();
    const refused = bridge.call("GET", "/a");
    const odd = bridge.call("GET", "/b");
    const empty = bridge.call("GET", "/c");
    ports[0]?.say({ type: "reply", id: 1, status: 404, body: { code: "download.missing" } });
    ports[0]?.say({ type: "reply", id: 2, status: 500, body: { code: 5 } });
    ports[0]?.say({ type: "reply", id: 3, status: 502, body: null });
    await expect(refused).rejects.toMatchObject({ code: "download.missing", message: "download.missing" });
    await expect(odd).rejects.toBeInstanceOf(BridgeError);
    await expect(odd).rejects.toMatchObject({ code: "http.500" });
    await expect(empty).rejects.toMatchObject({ code: "http.502", name: "BridgeError" });
  });

  it("rejects one call with the code of its failure and ignores an unknown id", async () => {
    const { bridge, ports } = setup();
    const lost = bridge.call("GET", "/a");
    ports[0]?.say({ type: "fail", id: 99, code: "x.y" });
    ports[0]?.say({ type: "reply", id: 98, status: 200, body: null });
    ports[0]?.say({ type: "reply", id: 97, status: 500, body: null });
    ports[0]?.say({ type: "fail", id: 1, code: "engine.not_started" });
    await expect(lost).rejects.toMatchObject({ code: "engine.not_started" });
  });

  it("rejects every waiting call when the host refuses the version", async () => {
    const { bridge, ports } = setup();
    const one = bridge.call("GET", "/a");
    const two = bridge.call("GET", "/b");
    ports[0]?.say({ type: "fail", id: 0, code: "host.version" });
    await expect(one).rejects.toMatchObject({ code: "host.version" });
    await expect(two).rejects.toMatchObject({ code: "host.version" });
  });

  it("says host.missing when the host is not there and engine.not_started when it went away, then connects again", async () => {
    const { bridge, ports } = setup();
    const missing = bridge.call("GET", "/a");
    ports[0]?.close();
    await expect(missing).rejects.toMatchObject({ code: "host.missing" });
    const gone = bridge.call("GET", "/b");
    expect(ports).toHaveLength(2);
    ports[1]?.say({ type: "hello", version: PROTOCOL_VERSION, engine: "0.1.0" });
    ports[1]?.close();
    await expect(gone).rejects.toMatchObject({ code: "engine.not_started" });
  });

  it("passes events on to every listener", () => {
    const { bridge, ports } = setup();
    const seen: unknown[] = [];
    bridge.listen(["download.added"], (event) => seen.push(["a", event]));
    bridge.listen([], (event) => seen.push(["b", event]));
    ports[0]?.say({ type: "event", event: { n: 1 } });
    expect(seen).toEqual([["a", { n: 1 }], ["b", { n: 1 }]]);
    expect(ports[0]?.sent.slice(1)).toEqual([
      { type: "listen", kinds: ["download.added"] },
      { type: "listen", kinds: [] },
    ]);
  });

  it("tracks whether the host had to start the engine from hello and replies", async () => {
    const { bridge, ports } = setup();
    expect(bridge.engineReady()).toBe(false);
    expect(bridge.startedEngine()).toBe(false);

    const first = bridge.call<string>("GET", "/health");
    ports[0]?.say({ type: "hello", version: PROTOCOL_VERSION, engine: "" });
    expect(bridge.startedEngine()).toBe(true);
    expect(bridge.engineReady()).toBe(false);
    ports[0]?.say({ type: "reply", id: 1, status: 200, body: "ok" });
    expect(await first).toBe("ok");
    expect(bridge.engineReady()).toBe(true);

    ports[0]?.close();
    expect(bridge.engineReady()).toBe(false);
    expect(bridge.startedEngine()).toBe(false);

    const second = bridge.call<string>("GET", "/health");
    ports[1]?.say({ type: "hello", version: PROTOCOL_VERSION, engine: "0.1.0" });
    expect(bridge.startedEngine()).toBe(false);
    expect(bridge.engineReady()).toBe(true);
    ports[1]?.say({ type: "reply", id: 2, status: 200, body: "ok" });
    expect(await second).toBe("ok");
  });

  it("reports the engine origin from hello and clears it when the host disconnects", () => {
    const { bridge, ports } = setup();
    expect(bridge.engineOrigin()).toBeUndefined();
    bridge.listen([], () => undefined);
    ports[0]?.say({ type: "hello", version: PROTOCOL_VERSION, engine: "0.1.0", port: 17485 });
    expect(bridge.engineOrigin()).toBe("http://127.0.0.1:17485");
    ports[0]?.close();
    expect(bridge.engineOrigin()).toBeUndefined();
  });

  it("leaves the origin unknown when hello has no usable port", () => {
    const { bridge, ports } = setup();
    bridge.listen([], () => undefined);
    ports[0]?.say({ type: "hello", version: PROTOCOL_VERSION, engine: "" });
    expect(bridge.engineOrigin()).toBeUndefined();
    ports[0]?.say({ type: "hello", version: PROTOCOL_VERSION, engine: "0.1.0", port: 0 });
    expect(bridge.engineOrigin()).toBeUndefined();
    ports[0]?.say({ type: "hello", version: PROTOCOL_VERSION, engine: "0.1.0", port: 65_536 });
    expect(bridge.engineOrigin()).toBeUndefined();
    ports[0]?.say({ type: "hello", version: PROTOCOL_VERSION, engine: "0.1.0", port: 17485.5 });
    expect(bridge.engineOrigin()).toBeUndefined();
  });
});

describe("the shared bridge", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("connects to the host by its name, once, for call and listen", async () => {
    const port = new FakePort();
    const connectNative = vi.fn(() => port);
    vi.stubGlobal("chrome", { runtime: { connectNative } });
    const answer = call<string>("GET", "/health");
    listen(["a"], () => undefined);
    port.say({ type: "reply", id: 1, status: 200, body: "ok" });
    expect(await answer).toBe("ok");
    expect(connectNative).toHaveBeenCalledTimes(1);
    expect(connectNative).toHaveBeenCalledWith("com.jooservices.xdownloader");
  });
});
