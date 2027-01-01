import { useCallback, useEffect, useSyncExternalStore } from "react";
import { api, ProblemError } from "../api-client/index.ts";
import { useConnection } from "./hooks.ts";
import { ifMatch } from "./if-match.ts";
import type { Saved } from "./store.ts";

type Entry = { value: Record<string, unknown>; etag: string };
type Patch = Record<string, unknown>;

/** One place on the engine that holds settings: a module (PATCH /modules/{id}/settings) or a queue (PATCH /queues/{id}). */
export interface SettingsTarget {
  key: string;
  read(): Promise<Entry | undefined>;
  write(etag: string, patch: Patch): Promise<void>;
}

export interface Setting<T> {
  value: T | undefined;
  ready: boolean;
  save(next: T): Promise<Saved>;
}

const viaGlobal = (request: Request) => globalThis.fetch(request);
const targets = new Map<string, SettingsTarget>();
const loading = new Map<string, Promise<void>>();
const chains = new Map<string, Promise<unknown>>();
const generation = new Map<string, number>();
const listeners = new Set<() => void>();
let entries: ReadonlyMap<string, Entry> = new Map();

/** The engine answers a refusal as a Problem, which the client throws; anything else that is not a success is the same as no answer. */
function succeeded(reply: { response: Response }): void {
  if (!reply.response.ok) {
    throw new Error(`engine answered ${reply.response.status}`);
  }
}

function remember<T extends SettingsTarget>(target: T): T {
  return (targets.get(target.key) as T | undefined) ?? (targets.set(target.key, target), target);
}

/** The settings of one module; the same object for the same module. */
export const moduleTarget = (id: string): SettingsTarget =>
  remember({
    key: `module:${id}`,
    async read() {
      const reply = await api.GET("/modules/{id}/settings", { params: { path: { id } }, fetch: viaGlobal });
      return reply.data === undefined ? undefined : { value: reply.data.value as Patch, etag: reply.response.headers.get("ETag") ?? "" };
    },
    async write(etag, patch) {
      const reply = await api.PATCH("/modules/{id}/settings", {
        params: { path: { id }, header: { "If-Match": ifMatch(etag) } },
        headers: { "Content-Type": "application/merge-patch+json" },
        body: patch,
        fetch: viaGlobal,
      });
      succeeded(reply);
    },
  });

/** The fields of one queue; the same object for the same queue. */
export const queueTarget = (id: string): SettingsTarget =>
  remember({
    key: `queue:${id}`,
    async read() {
      const queue = ((await api.GET("/queues", { fetch: viaGlobal })).data ?? []).find((one) => one.id === id);
      return queue === undefined ? undefined : { value: queue, etag: ifMatch(queue.revision) };
    },
    async write(etag, patch) {
      succeeded(await api.PATCH("/queues/{id}", { params: { path: { id }, header: { "If-Match": ifMatch(etag) } }, body: patch, fetch: viaGlobal }));
    },
  });

function publish(key: string, entry: Entry | undefined): void {
  const next = new Map(entries);
  if (entry === undefined) {
    next.delete(key);
  } else {
    next.set(key, entry);
  }
  entries = next;
  listeners.forEach((listener) => listener());
}

// What cannot be read again is forgotten: an old value and an old ETag must not pass as fresh.
// A read that finishes after a newer one, or after a save, is dropped: it must not put the old ETag back.
async function refresh(target: SettingsTarget): Promise<void> {
  const mine = (generation.get(target.key) ?? 0) + 1;
  generation.set(target.key, mine);
  const entry = await target.read().catch(() => undefined);
  if (generation.get(target.key) === mine) {
    publish(target.key, entry);
  }
}

// Controls of one page mount together: they share one read.
function load(target: SettingsTarget): void {
  if (!loading.has(target.key)) {
    loading.set(target.key, refresh(target).finally(() => loading.delete(target.key)));
  }
}

// Saves of one target go one after the other, so that each one carries the ETag that the one before has left.
function inTurn<T>(key: string, job: () => Promise<T>): Promise<T> {
  const run = (chains.get(key) ?? Promise.resolve()).then(job);
  chains.set(key, run);
  return run;
}

async function write(target: SettingsTarget, field: string, next: unknown): Promise<Saved> {
  try {
    await target.write(entries.get(target.key)?.etag ?? "", { [field]: next });
  } catch (error) {
    if (error instanceof ProblemError && error.status === 412) {
      await refresh(target);
      return { kind: "conflict" };
    }
    return error instanceof ProblemError
      ? { kind: "failed", code: error.code, ...(Object.keys(error.values).length > 0 && { values: error.values }) }
      : { kind: "failed", code: "engine.unreachable" };
  }
  await refresh(target);
  return { kind: "saved" };
}

const subscribe = (listener: () => void): (() => void) => {
  listeners.add(listener);
  return () => void listeners.delete(listener);
};

/** One field of a module or a queue: its value, and a way to save it alone. It is ready when the engine has answered.
 * `ask` false holds the read, so a caller can wait until it knows the target exists. */
export function useSetting<T>(target: SettingsTarget, field: string, ask = true): Setting<T> {
  const entry = useSyncExternalStore(subscribe, () => entries.get(target.key));
  const open = useConnection().state === "open";
  useEffect(() => {
    if (open && ask) {
      load(target);
    }
  }, [open, target, ask]);
  const save = useCallback((next: T) => inTurn(target.key, () => write(target, field, next)), [target, field]);
  return { value: entry?.value[field] as T | undefined, ready: open && entry !== undefined, save };
}

/** Forgets what was read; for tests. A read still open cannot write back into the next test. */
export function forgetSettings(): void {
  entries = new Map();
  loading.clear();
  chains.clear();
  generation.forEach((value, key) => generation.set(key, value + 1));
}
