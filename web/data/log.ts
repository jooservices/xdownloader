import { useEffect, useState } from "react";
import { api } from "../api-client/index.ts";
import type { components } from "../api-client/schema.ts";

export type LogEntry = components["schemas"]["LogEntry"];
type Page = { items: LogEntry[]; next: string | null };

const viaGlobal = (request: Request) => globalThis.fetch(request);

export async function readLog(id: string): Promise<LogEntry[]> {
  const items: LogEntry[] = [];
  let cursor: string | undefined;
  do {
    const query = cursor === undefined ? {} : { cursor };
    const reply = await api.GET("/downloads/{id}/log", { params: { path: { id }, query }, fetch: viaGlobal });
    const page = reply.data as Page;
    items.push(...page.items);
    cursor = page.next ?? undefined;
  } while (cursor !== undefined);
  return items;
}

/** The log of one download, read again when the stamp changes; undefined until the first answer. A log that cannot be read is empty. */
export function useDownloadLog(id: string, stamp: string): LogEntry[] | undefined {
  const [read, setRead] = useState<{ id: string; items: LogEntry[] }>();
  useEffect(() => {
    let alive = true;
    readLog(id).then(
      (items) => alive && setRead({ id, items }),
      () => alive && setRead((old) => (old?.id === id ? old : { id, items: [] })),
    );
    return () => void (alive = false);
  }, [id, stamp]);
  return read?.id === id ? read.items : undefined;
}
