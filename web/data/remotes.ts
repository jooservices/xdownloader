import { useEffect, useMemo, useRef, useState } from "react";
import { ProblemError, api } from "../api-client/index.ts";
import type { components } from "../api-client/schema.ts";
import type { NewDownload } from "./add.ts";
import { mutate, useEngineList, type EngineList } from "./categories.ts";
import { useConnection } from "./hooks.ts";
import type { Saved } from "./store.ts";

export type Remote = components["schemas"]["Remote"];
export type RemoteInput = Omit<Remote, "id">;
export type RemoteChange = Partial<RemoteInput>;
export type HostKeyInput = { fingerprint: string; replace?: boolean };
export type RemoteEntry = components["schemas"]["RemoteEntry"];
export type EntryFailure = { code: string; values: Record<string, string> };
export type Entries =
  | { status: "loading" }
  | { status: "ready"; items: RemoteEntry[]; next: string | null; more(): void; busy: boolean }
  | { status: "failed"; failure: EntryFailure; retry(): void };
export type Tree = { kind: "listed"; files: RemoteEntry[] } | ({ kind: "failed" } & EntryFailure);
export type Added = { kind: "added"; total: number } | { kind: "failed"; code: string; values: Record<string, string> };

const viaGlobal = (request: Request) => globalThis.fetch(request);
const UNREACHABLE = "engine.unreachable";

function failureOf(error: unknown): EntryFailure {
  return error instanceof ProblemError ? { code: error.code, values: error.values } : { code: UNREACHABLE, values: {} };
}

export async function readRemotes(): Promise<Remote[]> {
  return (await api.GET("/remotes", { fetch: viaGlobal })).data ?? [];
}

export const useRemoteBoard = (): EngineList<Remote> => useEngineList(readRemotes);

export const createRemote = (body: RemoteInput): Promise<Saved> => mutate(() => api.POST("/remotes", { body, fetch: viaGlobal }));

export const updateRemote = (id: string, body: RemoteChange): Promise<Saved> =>
  mutate(() => api.PATCH("/remotes/{id}", { params: { path: { id } }, body, fetch: viaGlobal }));

export const deleteRemote = (id: string): Promise<Saved> =>
  mutate(() => api.DELETE("/remotes/{id}", { params: { path: { id } }, fetch: viaGlobal }));

/** Save the SFTP host key that the user confirmed. A changed key needs replace true. */
export const trustHostKey = (id: string, body: HostKeyInput): Promise<Saved> =>
  mutate(() => api.POST("/remotes/{id}/host-keys", { params: { path: { id } }, body, fetch: viaGlobal }));

/** The secret of a sign-in goes to the engine once and stays there; only the id comes back. */
export async function createCredential(site: string, user: string, password: string): Promise<{ id: string } | EntryFailure> {
  try {
    const reply = await api.POST("/credentials", { body: { site, user, password, method: "auto" }, fetch: viaGlobal });
    return reply.data === undefined ? { code: "answer.empty", values: {} } : { id: reply.data.id };
  } catch (error) {
    return failureOf(error);
  }
}

type Page = { items: RemoteEntry[]; next: string | null };

async function readPage(id: string, path: string, cursor: string | null): Promise<Page> {
  const query = cursor === null ? { path } : { path, cursor };
  const reply = await api.GET("/remotes/{id}/entries", { params: { path: { id }, query }, fetch: viaGlobal });
  return reply.data ?? { items: [], next: null };
}

type Shown = { key: string; page: Page | EntryFailure | undefined; busy: boolean };

const isFailure = (page: Page | EntryFailure): page is EntryFailure => "code" in page;

/** One folder of a remote, page by page. The cursor of the engine asks for the next page. */
export function useEntries(id: string, path: string): Entries {
  const open = useConnection().state === "open";
  const key = `${id}\n${path}`;
  const [epoch, setEpoch] = useState(0);
  const [shown, setShown] = useState<Shown>({ key, page: undefined, busy: false });
  const reading = useRef(false);
  useEffect(() => {
    if (!open) return undefined;
    let alive = true;
    reading.current = false;
    setShown({ key, page: undefined, busy: false });
    readPage(id, path, null).then(
      (page) => alive && setShown({ key, page, busy: false }),
      (error: unknown) => alive && setShown({ key, page: failureOf(error), busy: false }),
    );
    return () => void (alive = false);
  }, [open, id, path, key, epoch]);
  const current = shown.key === key ? shown : undefined;
  return useMemo((): Entries => {
    const page = current?.page;
    if (page === undefined) return { status: "loading" };
    if (isFailure(page)) return { status: "failed", failure: page, retry: () => setEpoch((value) => value + 1) };
    const more = (): void => {
      if (page.next === null || reading.current) return;
      reading.current = true;
      setShown({ key, page, busy: true });
      const settle = (now: Shown, into: Shown): Shown => {
        reading.current = false;
        return now.key === key ? into : now;
      };
      readPage(id, path, page.next).then(
        (next) => setShown((now) => settle(now, { key, page: { items: [...page.items, ...next.items], next: next.next }, busy: false })),
        (error: unknown) => setShown((now) => settle(now, { key, page: failureOf(error), busy: false })),
      );
    };
    return { status: "ready", items: page.items, next: page.next, more, busy: current?.busy === true };
  }, [current, id, path, key]);
}

async function everything(id: string, path: string, into: RemoteEntry[], folders: string[]): Promise<void> {
  let cursor: string | null = null;
  do {
    const page: Page = await readPage(id, path, cursor);
    for (const entry of page.items) {
      if (entry.folder) folders.push(entry.path);
      else into.push(entry);
    }
    cursor = page.next;
  } while (cursor !== null);
}

/** Every file below a folder, subfolders included. */
export async function readTree(id: string, folder: string): Promise<Tree> {
  const files: RemoteEntry[] = [];
  const todo = [folder];
  try {
    for (let path = todo.pop(); path !== undefined; path = todo.pop()) await everything(id, path, files, todo);
    return { kind: "listed", files };
  } catch (error) {
    return { kind: "failed", ...failureOf(error) };
  }
}

/** POST /operations with action add: one operation for every link. */
export async function addLinks(links: NewDownload[]): Promise<Added> {
  try {
    await api.POST("/operations", { body: { action: "add", links }, fetch: viaGlobal });
    return { kind: "added", total: links.length };
  } catch (error) {
    return { kind: "failed", ...failureOf(error) };
  }
}
