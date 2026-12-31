import { useEffect, useState } from "react";
import { ProblemError, api } from "../api-client/index.ts";
import type { components } from "../api-client/schema.ts";

export type Tag = components["schemas"]["Tag"];
export type SavedFilterInput = { name: string; filter: string; pinned: boolean };
export type SavedFilterChange = { name?: string; filter?: string; pinned?: boolean };
export type FilterSaved = { kind: "saved" } | { kind: "failed"; code: string };

const viaGlobal = (request: Request) => globalThis.fetch(request);
const savedWatchers = new Set<() => void>();

/** Subscribes to changes of saved filters made by any view in this window. */
export function watchSavedFilters(listener: () => void): () => void {
  savedWatchers.add(listener);
  return () => void savedWatchers.delete(listener);
}

function notifySavedFilters(): void {
  savedWatchers.forEach((listener) => listener());
}

async function mutate(request: () => Promise<{ response: Response }>): Promise<FilterSaved> {
  try {
    const reply = await request();
    if (!reply.response.ok) {
      return { kind: "failed", code: "answer.empty" };
    }
    notifySavedFilters();
    return { kind: "saved" };
  } catch (error) {
    return { kind: "failed", code: error instanceof ProblemError ? error.code : "engine.unreachable" };
  }
}

/** POST /saved-filters. */
export const createSavedFilter = (body: SavedFilterInput): Promise<FilterSaved> =>
  mutate(() => api.POST("/saved-filters", { body, fetch: viaGlobal }));

/** PATCH /saved-filters/{id}. The API carries no revision or ETag for saved filters. */
export const updateSavedFilter = (id: string, body: SavedFilterChange): Promise<FilterSaved> =>
  mutate(() => api.PATCH("/saved-filters/{id}", { params: { path: { id } }, body, fetch: viaGlobal }));

/** DELETE /saved-filters/{id}. */
export const deleteSavedFilter = (id: string): Promise<FilterSaved> =>
  mutate(() => api.DELETE("/saved-filters/{id}", { params: { path: { id } }, fetch: viaGlobal }));

/** GET /tags, only requested while the engine advertises tags in GET /capabilities. */
export function useTags(enabled: boolean): Tag[] {
  const [items, setItems] = useState<Tag[]>([]);
  useEffect(() => {
    if (!enabled) {
      setItems([]);
      return undefined;
    }
    let alive = true;
    api.GET("/tags", { fetch: viaGlobal }).then(
      (reply) => alive && setItems(reply.data ?? []),
      () => alive && setItems([]),
    );
    return () => void (alive = false);
  }, [enabled]);
  return items;
}
