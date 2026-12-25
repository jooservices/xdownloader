import { useCallback, useEffect, useSyncExternalStore } from "react";
import { api, ProblemError } from "../api-client/index.ts";
import { useConnection } from "./hooks.ts";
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
const listeners = new Set<() => void>();
let entries: ReadonlyMap<string, Entry> = new Map();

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
      await api.PATCH("/modules/{id}/settings", {
        params: { path: { id }, header: { "If-Match": etag } },
        headers: { "Content-Type": "application/merge-patch+json" },
        body: patch,
        fetch: viaGlobal,
      });
    },
  });

/** The fields of one queue; the same object for the same queue. */
export const queueTarget = (id: string): SettingsTarget =>
  remember({
    key: `queue:${id}`,
    async read() {
      const queue = ((await api.GET("/queues", { fetch: viaGlobal })).data ?? []).find((one) => one.id === id);
      return queue === undefined ? undefined : { value: queue, etag: String(queue.revision) };
    },
    async write(etag, patch) {
      await api.PATCH("/queues/{id}", { params: { path: { id }, header: { "If-Match": etag } }, body: patch, fetch: viaGlobal });
    },
  });

function publish(key: string, entry: Entry): void {
  entries = new Map(entries).set(key, entry);
  listeners.forEach((listener) => listener());
}

async function refresh(target: SettingsTarget): Promise<void> {
  const entry = await target.read().catch(() => undefined);
  if (entry !== undefined) {
    publish(target.key, entry);
  }
}

// Controls of one page mount together: they share one read.
function load(target: SettingsTarget): void {
  if (!loading.has(target.key)) {
    loading.set(target.key, refresh(target).finally(() => loading.delete(target.key)));
  }
}

async function write(target: SettingsTarget, field: string, next: unknown): Promise<Saved> {
  try {
    await target.write(entries.get(target.key)?.etag ?? "", { [field]: next });
  } catch (error) {
    if (error instanceof ProblemError && error.status === 412) {
      await refresh(target);
      return { kind: "conflict" };
    }
    return { kind: "failed", code: error instanceof ProblemError ? error.code : "engine.unreachable" };
  }
  await refresh(target);
  return { kind: "saved" };
}

const subscribe = (listener: () => void): (() => void) => {
  listeners.add(listener);
  return () => void listeners.delete(listener);
};

/** One field of a module or a queue: its value, and a way to save it alone. It is ready when the engine has answered. */
export function useSetting<T>(target: SettingsTarget, field: string): Setting<T> {
  const entry = useSyncExternalStore(subscribe, () => entries.get(target.key));
  const open = useConnection().state === "open";
  useEffect(() => {
    if (open) {
      load(target);
    }
  }, [open, target]);
  const save = useCallback((next: T) => write(target, field, next), [target, field]);
  return { value: entry?.value[field] as T | undefined, ready: open && entry !== undefined, save };
}

/** Forgets what was read; for tests. */
export function forgetSettings(): void {
  entries = new Map();
  loading.clear();
}
