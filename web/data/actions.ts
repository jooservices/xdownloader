import { ProblemError, api } from "../api-client/index.ts";
import { readCapabilities, useList } from "./lists.ts";
import type { Download } from "./store.ts";

export type Outcome = { kind: "done" } | { kind: "failed"; code: string };
export type RowActions = {
  open(id: string, what: "file" | "folder"): Promise<Outcome>;
  again(download: Download): Promise<Outcome>;
};

const viaGlobal = (request: Request) => globalThis.fetch(request);

async function attempt(run: () => Promise<unknown>): Promise<Outcome> {
  try {
    await run();
    return { kind: "done" };
  } catch (error) {
    return { kind: "failed", code: error instanceof ProblemError ? error.code : "engine.unreachable" };
  }
}

// The file or its folder opens on the computer of the engine.
function open(id: string, what: "file" | "folder"): Promise<Outcome> {
  return attempt(() => api.POST("/downloads/{id}/openings", { params: { path: { id } }, body: { what }, fetch: viaGlobal }));
}

// The same link again, the old file replaced; the key is new, because the user asked again.
function again(download: Download): Promise<Outcome> {
  return attempt(() =>
    api.POST("/downloads", {
      params: { header: { "Idempotency-Key": crypto.randomUUID() } },
      body: { url: download.url, target: download.target, on_duplicate: "replace" },
      fetch: viaGlobal,
    }),
  );
}

const ACTIONS: RowActions = { open, again };

// The actions hold no state, so every component gets the same object.
export const useRowActions = (): RowActions => ACTIONS;

// What the engine offers on this computer, for example system.open and fleet.move. Without an answer: nothing.
export const useCapabilities = (): string[] => useList(readCapabilities);
