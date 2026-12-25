import { useEffect, useState } from "react";
import { api } from "../api-client/index.ts";
import type { components } from "../api-client/schema.ts";
import { useList } from "./lists.ts";

export type Module = components["schemas"]["Module"];
export type ModuleSettings = { schema: object; value: object; etag: string | null };

const viaGlobal = (request: Request) => globalThis.fetch(request);

export async function readModules(): Promise<Module[]> {
  return (await api.GET("/modules", { fetch: viaGlobal })).data ?? [];
}

export async function readModuleSettings(id: string): Promise<ModuleSettings | undefined> {
  const reply = await api.GET("/modules/{id}/settings", { params: { path: { id } }, fetch: viaGlobal });
  if (reply.data === undefined) {
    return undefined;
  }
  return { schema: reply.data.schema, value: reply.data.value, etag: reply.response.headers.get("ETag") };
}

/** The modules of the engine; empty until it answers, and when it has no such route. */
export const useModules = (): Module[] => useList(readModules);

/** The schema, the values and the ETag of one module; undefined while unknown or when the module is missing. */
export function useModuleSettings(id: string): ModuleSettings | undefined {
  const [settings, setSettings] = useState<ModuleSettings>();
  useEffect(() => {
    let alive = true;
    setSettings(undefined);
    readModuleSettings(id).then(
      (read) => alive && setSettings(read),
      () => undefined,
    );
    return () => void (alive = false);
  }, [id]);
  return settings;
}
