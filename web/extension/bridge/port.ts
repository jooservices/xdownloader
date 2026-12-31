import { HOST_NAME } from "../browsers/index.ts";

/** The version of the messages between the extension and the host; the host refuses another one. */
export const PROTOCOL_VERSION = 1;

type FromHost =
  | { type: "hello"; version: number; engine: string; port?: unknown }
  | { type: "reply"; id: number; status: number; body: unknown }
  | { type: "event"; event: unknown }
  | { type: "fail"; id: number; code: string };

interface Listener<A extends unknown[]> {
  addListener(callback: (...args: A) => void): void;
}

/** The part of `chrome.runtime.Port` that the bridge uses. */
export interface HostPort {
  postMessage(message: unknown): void;
  onMessage: Listener<[FromHost]>;
  onDisconnect: Listener<[]>;
}

/** A failure with the code of the host or of the engine, for example `engine.not_started`. */
export class BridgeError extends Error {
  readonly code: string;

  constructor(code: string) {
    super(code);
    this.name = "BridgeError";
    this.code = code;
  }
}

interface Pending {
  resolve(value: unknown): void;
  reject(error: BridgeError): void;
}

export interface Bridge {
  /** One call of the API; the path is below /api/v1. Rejects with the code of the failure. */
  call<T>(method: string, path: string, body?: unknown, headers?: [string, string][]): Promise<T>;
  /** Passes the events of these kinds (all when empty) on to `onEvent`. */
  listen(kinds: string[], onEvent: (event: unknown) => void): void;
  /** True once the open host session has reported a known engine or answered a call. */
  engineReady(): boolean;
  /** True when the open host session's hello reported no running engine (empty version). */
  startedEngine(): boolean;
  /** The origin of the engine reported by the open host session, or undefined when unknown. */
  engineOrigin(): string | undefined;
}

function originOf(port: unknown): string | undefined {
  if (typeof port !== "number" || !Number.isInteger(port) || port < 1 || port > 65_535) return undefined;
  return `http://127.0.0.1:${String(port)}`;
}

function problemCode(status: number, body: unknown): string {
  const code = (body as { code?: unknown } | null)?.code;
  return typeof code === "string" ? code : `http.${String(status)}`;
}

export function createBridge(connect: () => HostPort): Bridge {
  let port: HostPort | undefined;
  let greeted = false;
  let warm = false;
  let startedOnConnect = false;
  let origin: string | undefined;
  let nextId = 1;
  const pending = new Map<number, Pending>();
  const listeners: ((event: unknown) => void)[] = [];

  function failAll(code: string): void {
    const waiting = [...pending.values()];
    pending.clear();
    for (const one of waiting) one.reject(new BridgeError(code));
  }

  function settle(id: number, outcome: (waiting: Pending) => void): void {
    const waiting = pending.get(id);
    pending.delete(id);
    if (waiting !== undefined) outcome(waiting);
  }

  function answer(message: Extract<FromHost, { type: "reply" | "fail" }>): void {
    if (message.type === "fail") {
      if (message.id === 0) failAll(message.code);
      else settle(message.id, (waiting) => waiting.reject(new BridgeError(message.code)));
    } else if (message.status >= 200 && message.status < 300) {
      warm = true;
      settle(message.id, (waiting) => waiting.resolve(message.body));
    } else {
      warm = true;
      const code = problemCode(message.status, message.body);
      settle(message.id, (waiting) => waiting.reject(new BridgeError(code)));
    }
  }

  function receive(message: FromHost): void {
    if (message.type === "hello") {
      greeted = true;
      startedOnConnect = message.engine === "";
      origin = originOf(message.port);
      if (!startedOnConnect) warm = true;
    } else if (message.type === "event") {
      for (const listener of listeners) listener(message.event);
    } else {
      answer(message);
    }
  }

  function open(): HostPort {
    if (port !== undefined) return port;
    const fresh = connect();
    port = fresh;
    greeted = false;
    warm = false;
    startedOnConnect = false;
    origin = undefined;
    fresh.onMessage.addListener(receive);
    fresh.onDisconnect.addListener(() => {
      port = undefined;
      warm = false;
      startedOnConnect = false;
      origin = undefined;
      failAll(greeted ? "engine.not_started" : "host.missing");
    });
    fresh.postMessage({ type: "hello", version: PROTOCOL_VERSION });
    return fresh;
  }

  return {
    call<T>(method: string, path: string, body?: unknown, headers: [string, string][] = []): Promise<T> {
      return new Promise<T>((resolve, reject) => {
        const id = nextId++;
        pending.set(id, { resolve: resolve as (value: unknown) => void, reject });
        open().postMessage({ type: "call", id, method, path, headers, body: body ?? null });
      });
    },
    listen(kinds: string[], onEvent: (event: unknown) => void): void {
      listeners.push(onEvent);
      open().postMessage({ type: "listen", kinds });
    },
    engineReady: () => warm,
    startedEngine: () => startedOnConnect,
    engineOrigin: () => origin,
  };
}

let shared: Bridge | undefined;

function sharedBridge(): Bridge {
  shared ??= createBridge(() => chrome.runtime.connectNative(HOST_NAME) as unknown as HostPort);
  return shared;
}

/** One call of the API through the browser host; the host starts the engine when it does not run. */
export function call<T>(method: string, path: string, body?: unknown, headers?: [string, string][]): Promise<T> {
  return sharedBridge().call<T>(method, path, body, headers);
}

/** Passes the events of the engine on; see `Bridge.listen`. */
export function listen(kinds: string[], onEvent: (event: unknown) => void): void {
  sharedBridge().listen(kinds, onEvent);
}
