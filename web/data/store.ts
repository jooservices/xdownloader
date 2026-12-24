import { ProblemError, api } from "../api-client/index.ts";
import type { components } from "../api-client/schema.ts";

export type Download = components["schemas"]["Download"];
export type Progress = components["schemas"]["Progress"];
export type Event = components["schemas"]["Event"];
export type Connection = "open" | "offline" | "engine_stopped" | "signed_out" | "other_version";

const viaGlobal = (request: Request) => globalThis.fetch(request);

// What the views read: downloads, the latest progress and the state of the connection.
// A listener is kept per key, so a progress of one download wakes only the components that ask for it.
export function createStore() {
  const downloads = new Map<string, Download>();
  const latest = new Map<string, Progress>();
  const listeners = new Map<string, Set<() => void>>();
  let state: Connection = "open";

  function notify(key: string): void {
    listeners.get(key)?.forEach((fn) => fn());
  }

  function watch(key: string, fn: () => void): () => void {
    const set = listeners.get(key) ?? new Set<() => void>();
    listeners.set(key, set.add(fn));
    return () => void set.delete(fn);
  }

  function put(item: Download): void {
    downloads.set(item.id, item);
    notify(`d:${item.id}`);
  }

  function drop(id: string): void {
    downloads.delete(id);
    notify(`d:${id}`);
  }

  async function load(id: string): Promise<void> {
    try {
      const reply = await api.GET("/downloads/{id}", { params: { path: { id } }, fetch: viaGlobal });
      if (reply.data) {
        put(reply.data);
      }
    } catch (error) {
      if (error instanceof ProblemError && error.status === 404) {
        drop(id);
      }
    }
  }

  async function readAll(): Promise<Download[]> {
    const items: Download[] = [];
    let cursor: string | undefined;
    do {
      const query = cursor === undefined ? {} : { cursor };
      const reply = await api.GET("/downloads", { params: { query }, fetch: viaGlobal });
      if (!reply.data) {
        throw new Error("list");
      }
      items.push(...reply.data.items);
      cursor = reply.data.next ?? undefined;
    } while (cursor !== undefined);
    return items;
  }

  // The list wins over what is held when it is not older; a held download that the list does not name is read alone.
  async function reloadAll(): Promise<void> {
    try {
      const items = await readAll();
      const named = new Set(items.map((item) => item.id));
      items.forEach((item) => {
        const have = downloads.get(item.id);
        if (have === undefined || item.revision >= have.revision) {
          put(item);
        }
      });
      await Promise.all([...downloads.keys()].filter((id) => !named.has(id)).map(load));
    } catch {
      // the old list stays; the next reload or event fixes it
    }
  }

  function stale(id: string, event: Event): boolean {
    const have = downloads.get(id);
    return have !== undefined && event.revision !== undefined && event.revision <= have.revision;
  }

  async function apply(event: Event): Promise<void> {
    if (event.id === undefined) {
      return;
    }
    if (event.kind === "removed") {
      drop(event.id);
    } else if (event.kind === "changed" && !stale(event.id, event)) {
      await load(event.id);
    }
  }

  return {
    download: (id: string) => downloads.get(id),
    progress: (id: string) => latest.get(id),
    connection: () => state,
    watchDownload: (id: string, fn: () => void) => watch(`d:${id}`, fn),
    watchProgress: (id: string, fn: () => void) => watch(`p:${id}`, fn),
    watchConnection: (fn: () => void) => watch("c", fn),
    setProgress(items: Progress[]): void {
      items.forEach((item) => {
        latest.set(item.id, item);
        notify(`p:${item.id}`);
      });
    },
    setConnection(next: Connection): void {
      state = next;
      notify("c");
    },
    ensure: (id: string): Promise<void> => (downloads.has(id) ? Promise.resolve() : load(id)),
    apply,
    reloadAll,
  };
}

export type Store = ReturnType<typeof createStore>;
export const store: Store = createStore();
