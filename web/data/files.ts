import { useCallback, useEffect, useState } from "react";
import { ProblemError, api } from "../api-client/index.ts";
import type { components } from "../api-client/schema.ts";

export type FileEntry = components["schemas"]["FileEntry"];
type FilesState = { status: "loading" | "ready" | "failed"; entries: FileEntry[]; code: string };

const viaGlobal = (request: Request) => globalThis.fetch(request);

function codeOf(error: unknown): string {
  if (error instanceof ProblemError) return error.code;
  return error instanceof Error && error.message === "answer.empty" ? "answer.empty" : "engine.unreachable";
}

export async function readDownloadFiles(id: string): Promise<FileEntry[]> {
  const reply = await api.GET("/downloads/{id}/files", { params: { path: { id } }, fetch: viaGlobal });
  if (reply.data === undefined) {
    throw new Error("answer.empty");
  }
  return reply.data;
}

export async function patchDownloadFiles(id: string, paths: string[], selected: boolean): Promise<FileEntry[]> {
  const reply = await api.PATCH("/downloads/{id}/files", {
    params: { path: { id } },
    body: { paths, selected },
    fetch: viaGlobal,
  });
  if (reply.data === undefined) {
    throw new Error("answer.empty");
  }
  return reply.data;
}

export function downloadContentUrl(id: string, path?: string): string {
  const query = path === undefined ? "" : `?path=${encodeURIComponent(path)}`;
  return `/api/v1/downloads/${encodeURIComponent(id)}/content${query}`;
}

/** Reads archive files again when the id, connection stamp, or explicit retry changes. */
export function useDownloadFiles(id: string, stamp: string, enabled = true) {
  const [loaded, setLoaded] = useState<{ id: string } & FilesState>({ id, status: "loading", entries: [], code: "" });
  const [refresh, setRefresh] = useState(0);
  const [pending, setPending] = useState(false);

  useEffect(() => {
    let alive = true;
    if (!enabled) {
      return () => void (alive = false);
    }
    setLoaded((old) => ({ id, status: "loading", entries: old.id === id ? old.entries : [], code: "" }));
    void readDownloadFiles(id).then(
      (entries) => alive && setLoaded({ id, status: "ready", entries, code: "" }),
      (error: unknown) =>
        alive &&
        setLoaded((old) => ({
          id,
          status: "failed",
          entries: old.entries,
          code: codeOf(error),
        })),
    );
    return () => void (alive = false);
  }, [id, stamp, refresh, enabled]);

  const choose = useCallback(
    async (paths: string[], selected: boolean): Promise<boolean> => {
      if (paths.length === 0 || pending) {
        return false;
      }
      setPending(true);
      try {
        const entries = await patchDownloadFiles(id, paths, selected);
        setLoaded({ id, status: "ready", entries, code: "" });
        return true;
      } catch (error) {
        setLoaded((old) => old.id !== id ? old : { ...old, code: codeOf(error) });
        return false;
      } finally {
        setPending(false);
      }
    },
    [id, pending],
  );

  const reload = useCallback(() => setRefresh((value) => value + 1), []);
  const current = loaded.id === id ? loaded : { id, status: "loading" as const, entries: [], code: "" };
  return { ...current, pending, choose, reload };
}
