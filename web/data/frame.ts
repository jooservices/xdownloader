import { useCallback, useEffect, useState, useSyncExternalStore } from "react";
import { ProblemError, api, preferencesAccentValues } from "../api-client/index.ts";
import type { components } from "../api-client/schema.ts";
import { subscribe } from "./events.ts";
import { moduleTarget, useSetting } from "./engine-settings.ts";
import { useConnection } from "./hooks.ts";
import { watchSavedFilters } from "./filters.ts";
import { useModules } from "./modules.ts";
import { parsePreferences, type ApiPreferences, type Preferences } from "./preferences.ts";
import type { Saved } from "./store.ts";

export type Summary = components["schemas"]["Summary"];
export type Capabilities = components["schemas"]["Capabilities"];
export type SavedFilter = components["schemas"]["SavedFilter"];
export type { Preferences };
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

/** Named filters; empty while the engine has no such route. Reloads when any view changes them. */
export function useSavedFilters(): SavedFilter[] {
  const [items, setItems] = useState<SavedFilter[]>([]);
  useEffect(() => {
    let alive = true;
    const load = () =>
      void readSavedFilters().then(
        (list) => alive && setItems(list),
        () => undefined,
      );
    load();
    const stop = watchSavedFilters(load);
    return () => {
      alive = false;
      stop();
    };
  }, []);
  return items;
}

function failed(error: unknown): Saved {
  return error instanceof ProblemError ? { kind: "failed", code: error.code } : { kind: "failed", code: "engine.unreachable" };
}

/** The speed limit of the whole engine: core setting bytes_per_sec, null is no limit.
 * The same entry and ETag as the settings page. The module list is read first, so a missing "core" is not requested. */
export function useSpeedLimit(): SpeedLimit {
  const present = useModules().some((module) => module.id === "core");
  const limit = useSetting<number | null>(moduleTarget("core"), "bytes_per_sec", present);
  const presets = useSetting<(number | null)[] | undefined>(moduleTarget("core"), "speed_presets", present);
  if (!present || !limit.ready) {
    return UNKNOWN_LIMIT;
  }
  return { ready: true, limit: limit.value ?? null, presets: presets.value ?? DEFAULT_PRESETS, set: (next) => limit.save(next) };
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
          publish(parsePreferences(next));
        }
      });
    }
  }, []);
  const change = useCallback(async (patch: Partial<Preferences>): Promise<Saved> => {
    try {
      const reply = await api.PATCH("/me/preferences", { body: patch as Partial<ApiPreferences>, fetch: viaGlobal });
      if (reply.data === undefined) {
        return { kind: "failed", code: "answer.empty" };
      }
      publish(parsePreferences(reply.data));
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
