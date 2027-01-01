import { useEffect, useMemo, useState } from "react";
import { ProblemError, api } from "../api-client/index.ts";
import type { components } from "../api-client/schema.ts";
import { useConnection } from "./hooks.ts";
import type { Saved } from "./store.ts";

export type Category = components["schemas"]["Category"];
export type CategoryInput = Pick<Category, "name" | "extensions" | "sites" | "root" | "pattern" | "position">;
export type CategoryChange = Partial<CategoryInput>;
type Tag = components["schemas"]["Tag"];
export type ListStatus = "loading" | "ready" | "failed";
export type EngineList<T> = { status: ListStatus; items: T[]; reload(): void };
export type CategoryBoard = { status: ListStatus; categories: Category[]; reload(): void };
export type TagBoard = { status: ListStatus; tags: Tag[]; reload(): void };

const viaGlobal = (request: Request) => globalThis.fetch(request);

export async function readCategories(): Promise<Category[]> {
  return (await api.GET("/categories", { fetch: viaGlobal })).data ?? [];
}

export async function readTags(): Promise<Tag[]> {
  return (await api.GET("/tags", { fetch: viaGlobal })).data ?? [];
}

export async function mutate(request: () => Promise<{ response: Response }>): Promise<Saved> {
  try {
    const reply = await request();
    return reply.response.ok ? { kind: "saved" } : { kind: "failed", code: "answer.empty" };
  } catch (error) {
    if (!(error instanceof ProblemError)) return { kind: "failed", code: "engine.unreachable" };
    return Object.keys(error.values).length > 0 ? { kind: "failed", code: error.code, values: error.values } : { kind: "failed", code: error.code };
  }
}

export const createCategory = (body: CategoryInput): Promise<Saved> =>
  mutate(() => api.POST("/categories", { body, fetch: viaGlobal }));

export const updateCategory = (id: string, body: CategoryChange): Promise<Saved> =>
  mutate(() => api.PATCH("/categories/{id}", { params: { path: { id } }, body, fetch: viaGlobal }));

export const deleteCategory = (id: string): Promise<Saved> =>
  mutate(() => api.DELETE("/categories/{id}", { params: { path: { id } }, fetch: viaGlobal }));

export const deleteTag = (name: string): Promise<Saved> =>
  mutate(() => api.DELETE("/tags/{name}", { params: { path: { name } }, fetch: viaGlobal }));

export function useEngineList<T>(read: () => Promise<T[]>): EngineList<T> {
  const open = useConnection().state === "open";
  const [epoch, setEpoch] = useState(0);
  const [current, setCurrent] = useState<{ status: ListStatus; items: T[] }>({ status: "loading", items: [] });
  useEffect(() => {
    if (!open) return undefined;
    let alive = true;
    read().then(
      (items) => alive && setCurrent({ status: "ready", items }),
      () => alive && setCurrent((now) => ({ ...now, status: "failed" })),
    );
    return () => void (alive = false);
  }, [open, epoch, read]);
  return useMemo(() => ({ ...current, reload: () => setEpoch((value) => value + 1) }), [current]);
}

export function useCategoryBoard(): CategoryBoard {
  const list = useEngineList(readCategories);
  return { status: list.status, categories: list.items, reload: list.reload };
}

export function useTagBoard(): TagBoard {
  const list = useEngineList(readTags);
  return { status: list.status, tags: list.items, reload: list.reload };
}
