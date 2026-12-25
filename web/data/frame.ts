import { useCallback, useEffect, useState, useSyncExternalStore } from "react";
import { ProblemError, api, preferencesAccentValues } from "../api-client/index.ts";
import type { components } from "../api-client/schema.ts";
import { ifMatch } from "./if-match.ts";
import { subscribe } from "./events.ts";
import { useConnection } from "./hooks.ts";
import { useList } from "./lists.ts";
import type { Saved } from "./store.ts";

export type Summary = components["schemas"]["Summary"];
export type Capabilities = components["schemas"]["Capabilities"];
export type SavedFilter = components["schemas"]["SavedFilter"];
export type Preferences = components["schemas"]["Preferences"];
export type SpeedLimit = { ready: boolean; limit: number | null; presets: (number | null)[]; set(limit: number | null): Promise<Saved> };
const UNKNOWN_LIMIT: SpeedLimit = { ready: false, limit: null, presets: [], set: async () => ({ kind: "failed", code: "settings.unknown" }) };

const viaGlobal = (request: Request) => globalThis.fetch(request);
const EVENTS = ["completed", "failed", "changed", "removed", "module"] as const;
const SUMMARY_WAIT_MS = 1000;
const DEFAULT_PRESETS: (number | null)[] = [1_000_000, 5_000_000, null];

/** Runs at once, then at most once in `wait` ms; asks that come in between make one run at the end. */
export function throttle(run: () => void, wait: number) {
  let last = -Infinity;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const fire = () => {
    timer = undefined;
    last = Date.now();
    run();
  };
  return {
    call(): void {
      if (timer !== undefined) {
        return;
      }
      const gap = last + wait - Date.now();
      if (gap <= 0) {
        fire();
      } else {
        timer = setTimeout(fire, gap);
      }
    },
    cancel(): void {
      clearTimeout(timer);
      timer = undefined;
    },
  };
}

async function attempt<T>(read: () => Promise<T | undefined>): Promise<T | undefined> {
  try {
    return await read();
  } catch {
    return undefined;
  }
}

/** The counts and the total speed. They are unknown (undefined) until the engine has answered once. */
export function useSummary(): Summary | undefined {
  const { state } = useConnection();
  const [summary, setSummary] = useState<Summary>();
  useEffect(() => {
    if (state !== "open") {
      return undefined;
    }
    let alive = true;
    const load = () =>
      void attempt(async () => (await api.GET("/summary", { fetch: viaGlobal })).data).then((next) => {
        if (alive && next !== undefined) {
          setSummary(next);
        }
      });
    const gate = throttle(load, SUMMARY_WAIT_MS);
    gate.call();
    const stop = subscribe([...EVENTS], gate.call);
    return () => {
      alive = false;
      gate.cancel();
      stop();
    };
  }, [state]);
  return summary;
}

/** What this engine can do; undefined until it has said. */
export function useCapabilities(): Capabilities | undefined {
  const [capabilities, setCapabilities] = useState<Capabilities>();
  useEffect(() => {
    let alive = true;
    void attempt(async () => (await api.GET("/capabilities", { fetch: viaGlobal })).data).then((next) => alive && setCapabilities(next));
    return () => void (alive = false);
  }, []);
  return capabilities;
}

async function readSavedFilters(): Promise<SavedFilter[]> {
  return (await api.GET("/saved-filters", { fetch: viaGlobal })).data ?? [];
}

/** Named filters; empty while the engine has no such route (XDWL-215 builds it later). */
export const useSavedFilters = (): SavedFilter[] => useList(readSavedFilters);

type CoreSettings = { limit: number | null; presets: (number | null)[]; etag: string | null };

// The engine may have no module "core" (yet): ask its list first, so that no request for a missing module is made.
async function readCore(): Promise<CoreSettings | undefined> {
  const modules = (await api.GET("/modules", { fetch: viaGlobal })).data;
  if (!modules?.some((module) => module.id === "core")) {
    return undefined;
  }
  const reply = await api.GET("/modules/{id}/settings", { params: { path: { id: "core" } }, fetch: viaGlobal });
  const value = reply.data?.value;
  if (value === undefined) {
    return undefined;
  }
  return {
    limit: (value["bytes_per_sec"] as number | null | undefined) ?? null,
    presets: (value["speed_presets"] as (number | null)[] | undefined) ?? DEFAULT_PRESETS,
    etag: reply.response.headers.get("ETag"),
  };
}

function failed(error: unknown): Saved {
  return error instanceof ProblemError ? { kind: "failed", code: error.code } : { kind: "failed", code: "engine.unreachable" };
}

async function writeLimit(core: CoreSettings, refresh: () => Promise<void>, limit: number | null): Promise<Saved> {
  try {
    await api.PATCH("/modules/{id}/settings", {
      params: { path: { id: "core" }, header: { "If-Match": ifMatch(core.etag ?? "") } },
      headers: { "Content-Type": "application/merge-patch+json" },
      body: { bytes_per_sec: limit },
      fetch: viaGlobal,
    });
    await refresh();
    return { kind: "saved" };
  } catch (error) {
    if (error instanceof ProblemError && error.status === 412) {
      await refresh();
      return { kind: "conflict" };
    }
    return failed(error);
  }
}

/** The speed limit of the whole engine: core setting bytes_per_sec, null is no limit. */
export function useSpeedLimit(): SpeedLimit {
  const [core, setCore] = useState<CoreSettings>();
  const refresh = useCallback(async () => setCore(await attempt(readCore)), []);
  useEffect(() => void refresh(), [refresh]);
  if (core === undefined) {
    return UNKNOWN_LIMIT;
  }
  return { ready: true, limit: core.limit, presets: core.presets, set: (limit) => writeLimit(core, refresh, limit) };
}

/** The values of the accent, as the API lists them (generated from api/openapi.yaml). */
export const ACCENTS: ReadonlyArray<Preferences["accent"]> = preferencesAccentValues;

// One copy of the preferences for the whole app, so a change made in one view shows at once in every other.
let shared: Preferences | undefined;
let reading = false;
const watchers = new Set<() => void>();
const publish = (next: Preferences | undefined): void => {
  shared = next;
  watchers.forEach((watch) => watch());
};
const watchPreferences = (watch: () => void): (() => void) => {
  watchers.add(watch);
  return () => {
    watchers.delete(watch);
    if (watchers.size === 0) {
      shared = undefined;
    }
  };
};
const readShared = (): Preferences | undefined => shared;

/** The preferences of the signed-in user and a way to change some of them. */
export function usePreferences(): { preferences: Preferences | undefined; change(patch: Partial<Preferences>): Promise<Saved> } {
  const preferences = useSyncExternalStore(watchPreferences, readShared);
  useEffect(() => {
    if (shared === undefined && !reading) {
      reading = true;
      void attempt(async () => (await api.GET("/me/preferences", { fetch: viaGlobal })).data).then((next) => {
        reading = false;
        if (next !== undefined && watchers.size > 0) {
          publish(next);
        }
      });
    }
  }, []);
  const change = useCallback(async (patch: Partial<Preferences>): Promise<Saved> => {
    try {
      const reply = await api.PATCH("/me/preferences", { body: patch, fetch: viaGlobal });
      if (reply.data === undefined) {
        return { kind: "failed", code: "answer.empty" };
      }
      publish(reply.data);
      return { kind: "saved" };
    } catch (error) {
      return failed(error);
    }
  }, []);
  return { preferences, change };
}

/** Pause every download: one operation with an empty filter. */
export async function pauseAll(): Promise<Saved> {
  try {
    await api.POST("/operations", { body: { action: "pause", filter: "" }, fetch: viaGlobal });
    return { kind: "saved" };
  } catch (error) {
    return failed(error);
  }
}
