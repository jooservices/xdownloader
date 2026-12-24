import { useEffect, useMemo, useSyncExternalStore } from "react";
import { getClient } from "./events.ts";
import { store, type Connection, type Download, type Progress } from "./store.ts";

export function useDownload(id: string): Download | undefined {
  useEffect(() => {
    getClient().start();
    void store.ensure(id);
  }, [id]);
  return useSyncExternalStore(
    (fn) => store.watchDownload(id, fn),
    () => store.download(id),
  );
}

// Only the components that ask for this id render again when its progress changes.
export function useProgress(id: string): Progress | undefined {
  useEffect(() => getClient().start(), []);
  return useSyncExternalStore(
    (fn) => store.watchProgress(id, fn),
    () => store.progress(id),
  );
}

export function useConnection(): { state: Connection; retry(): void } {
  useEffect(() => getClient().start(), []);
  const state = useSyncExternalStore(store.watchConnection, store.connection);
  return useMemo(() => ({ state, retry: () => getClient().retry() }), [state]);
}
