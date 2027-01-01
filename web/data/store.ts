import { ProblemError, api } from "../api-client/index.ts";
import type { components } from "../api-client/schema.ts";
import { ifMatch } from "./if-match.ts";

export type Download = components["schemas"]["Download"];
export type Progress = components["schemas"]["Progress"];
export type Event = components["schemas"]["Event"];
export type DownloadChange = components["schemas"]["DownloadChange"];
export type Saved =
  | { kind: "saved" }
  | { kind: "conflict" }
  | { kind: "failed"; code: string; values?: Record<string, string> };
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

  // One PATCH with the revision the user saw. A 412 reads the newer download and keeps it for the view to show.
  async function change(id: string, body: DownloadChange): Promise<Saved> {
    const have = downloads.get(id);
    if (have === undefined) {
      return { kind: "failed", code: "download.missing" };
    }
    try {
      const reply = await api.PATCH("/downloads/{id}", {
        params: { path: { id }, header: { "If-Match": ifMatch(have.revision) } },
        body,
        fetch: viaGlobal,
      });
      if (reply.data === undefined) {
        return { kind: "failed", code: "answer.empty" };
      }
      put(reply.data);
      return { kind: "saved" };
    } catch (error) {
      return settle(id, error);
    }
  }

  async function settle(id: string, error: unknown): Promise<Saved> {
    if (!(error instanceof ProblemError)) {
      return { kind: "failed", code: "engine.unreachable" };
    }
    if (error.status === 412) {
      await load(id);
      return { kind: "conflict" };
    }
    return { kind: "failed", code: error.code };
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

  // What a list read is held unless the store already has a newer revision of it.
  function seed(items: Download[]): void {
    items.forEach((item) => {
      const have = downloads.get(item.id);
      if (have === undefined || item.revision >= have.revision) {
        put(item);
      }
    });
  }

  // The list wins over what is held when it is not older; a held download that the list does not name is read alone.
  async function reloadAll(): Promise<void> {
    try {
      const items = await readAll();
      const named = new Set(items.map((item) => item.id));
      seed(items);
      await Promise.all([...downloads.keys()].filter((id) => !named.has(id)).map(load));
    } catch {
      // the old list stays; the next reload or event fixes it
    }
  }

  function ended(item: Download | undefined): boolean {
    return item?.state === "completed" || item?.state === "failed";
  }

  function stale(id: string, event: Event): boolean {
    const have = downloads.get(id);
    return have !== undefined && event.revision !== undefined && event.revision <= have.revision;
  }

  // The engine tells the end of a download with `completed` or `failed`, which carry no revision: the state, the size and
  // the finish are read again, so the row leaves "running" at once.
  async function apply(event: Event): Promise<void> {
    if (event.id === undefined) {
      return;
    }
    if (event.kind === "removed") {
      drop(event.id);
    } else if (event.kind === "completed" || event.kind === "failed" || (event.kind === "changed" && !stale(event.id, event))) {
      await load(event.id);
    }
  }

  return {
    download: (id: string) => downloads.get(id),
    // The last frame of a download that has ended is older than its row (a frame can even arrive after the end), so it is not shown.
    progress: (id: string) => (ended(downloads.get(id)) ? undefined : latest.get(id)),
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
    change,
    seed,
    ensure: (id: string): Promise<void> => (downloads.has(id) ? Promise.resolve() : load(id)),
    apply,
    reloadAll,
  };
}

export type Store = ReturnType<typeof createStore>;
export const store: Store = createStore();
