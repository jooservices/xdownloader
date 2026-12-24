import { useEffect, useState } from "react";
import { api } from "../api-client/index.ts";
import type { components } from "../api-client/schema.ts";

export type Lane = components["schemas"]["Lane"];
export type Credential = components["schemas"]["Credential"];

const viaGlobal = (request: Request) => globalThis.fetch(request);

export async function readLanes(): Promise<Lane[]> {
  return (await api.GET("/lanes", { fetch: viaGlobal })).data ?? [];
}

export async function readCredentials(): Promise<Credential[]> {
  return (await api.GET("/credentials", { fetch: viaGlobal })).data ?? [];
}

// A list the engine does not give stays empty: the choice "automatic" is always there.
export function useList<T>(read: () => Promise<T[]>): T[] {
  const [items, setItems] = useState<T[]>([]);
  useEffect(() => {
    let alive = true;
    read().then(
      (list) => alive && setItems(list),
      () => undefined,
    );
    return () => void (alive = false);
  }, [read]);
  return items;
}
