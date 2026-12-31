import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { ProblemError, api } from "../api-client/index.ts";
import { getClient } from "./events.ts";
import { useConnection } from "./hooks.ts";
import { store, type Download } from "./store.ts";

export type ListQuery = { q: string; filter: string; sort: string; limit?: number };
export type Listing = { status: "loading" | "ready" | "failed"; total: number; code: string; version: number };
export type DownloadList = Listing & {
  at(index: number): Download | undefined;
  indexOf(id: string): number | undefined;
  loaded(): string[];
  need(index: number): void;
  reload(): void;
};

export const PAGE = 100;
// A jump with the scroll bar reads from this many rows before the wanted one, so the rows around it are there too.
export const BEFORE = 50;
export const UNREACHABLE = "engine.unreachable";

const viaGlobal = (request: Request) => globalThis.fetch(request);

function codeOf(error: unknown): string {
  return error instanceof ProblemError ? error.code : UNREACHABLE;
}

function wanted(query: ListQuery): { q?: string; filter?: string; sort: string } {
  return {
    sort: query.sort,
    ...(query.q === "" ? {} : { q: query.q }),
    ...(query.filter === "" ? {} : { filter: query.filter }),
  };
}

// The rows of one list of the engine, by place. Pages of 100 follow the cursor; a jump asks with skip.
export function createListing(query: ListQuery) {
  const items = new Map<number, Download>();
  const places = new Map<string, number>();
  const cursors = new Map<number, string>();
  const asked = new Set<number>();
  const listeners = new Set<() => void>();
  let now: Listing = { status: "loading", total: 0, code: "", version: 0 };

  function publish(change: Partial<Listing>): void {
    now = { ...now, ...change, version: now.version + 1 };
    listeners.forEach((fn) => fn());
  }

  function accept(start: number, page: { items: Download[]; next: string | null; total: number }): void {
    page.items.forEach((item, at) => {
      items.set(start + at, item);
      places.set(item.id, start + at);
    });
    store.seed(page.items);
    if (page.next !== null) {
      cursors.set(start + page.items.length, page.next);
    }
    publish({ status: "ready", total: page.total, code: "" });
  }

  async function read(start: number, cursor: string | undefined): Promise<void> {
    asked.add(start);
    const place = cursor === undefined ? (start > 0 ? { skip: String(start) } : {}) : { cursor };
    try {
      const reply = await api.GET("/downloads", { params: { query: { ...wanted(query), limit: query.limit ?? PAGE, ...place } }, fetch: viaGlobal });
      if (reply.data === undefined) {
        asked.delete(start);
        publish({ status: "failed", code: "answer.empty" });
        return;
      }
      accept(start, reply.data);
    } catch (error) {
      asked.delete(start);
      publish({ status: "failed", code: codeOf(error) });
    }
  }

  function need(index: number): void {
    const cursor = cursors.get(index);
    const start = cursor === undefined ? Math.max(0, index - BEFORE) : index;
    if (items.has(index) || [...asked].some((from) => from <= index && index < from + PAGE)) {
      return;
    }
    void read(start, cursor);
  }

  return {
    at: (index: number) => items.get(index),
    indexOf: (id: string) => places.get(id),
    loaded: () => [...items].sort((a, b) => a[0] - b[0]).map(([, item]) => item.id),
    need,
    snapshot: () => now,
    watch(fn: () => void): () => void {
      listeners.add(fn);
      return () => void listeners.delete(fn);
    },
  };
}

// The list of downloads for the view: reads when the query changes and again when the engine is back.
export function useDownloadList(query: ListQuery): DownloadList {
  const { q, filter, sort, limit } = query;
  const [epoch, setEpoch] = useState(0);
  const listing = useMemo(() => createListing({ q, filter, sort, ...(limit === undefined ? {} : { limit }) }), [q, filter, sort, limit, epoch]);
  const seen = useSyncExternalStore(listing.watch, listing.snapshot);
  const open = useConnection().state === "open";
  const wasOff = useRef(false);
  const reload = useCallback(() => setEpoch((n) => n + 1), []);
  useEffect(() => getClient().start(), []);
  useEffect(() => listing.need(0), [listing]);
  useEffect(() => {
    if (!open) {
      wasOff.current = true;
    } else if (wasOff.current) {
      wasOff.current = false;
      reload();
    }
  }, [open, reload]);
  return useMemo(() => ({ ...seen, at: listing.at, indexOf: listing.indexOf, loaded: listing.loaded, need: listing.need, reload }), [seen, listing, reload]);
}
