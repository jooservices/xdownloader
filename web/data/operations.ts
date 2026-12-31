import { ProblemError, api } from "../api-client/index.ts";
import type { components } from "../api-client/schema.ts";
import { store, type Saved } from "./store.ts";

type Wire = components["schemas"]["Operation"];
export type Keep = "keep" | "trash" | "delete";
/** Which downloads: these ids, or everything the filter finds, also what is not loaded. */
export type Scope = { ids: string[] } | { filter: string };
export type Item = { id: string; ok: boolean; code: string | null; values?: Record<string, string> };
export type Ran = { kind: "done"; id: string; results: Item[]; undoUntil: number | null } | { kind: "failed"; code: string };

const viaGlobal = (request: Request) => globalThis.fetch(request);
const UNREACHABLE = "engine.unreachable";

function codeOf(error: unknown): string {
  return error instanceof ProblemError ? error.code : UNREACHABLE;
}

function ran(operation: Wire): Ran {
  return {
    kind: "done",
    id: operation.id,
    results: operation.results.map((r) => ({ id: r.id, ok: r.ok, code: r.problem?.code ?? null, values: r.problem?.values ?? {} })),
    undoUntil: operation.undo_until === null ? null : Date.parse(operation.undo_until),
  };
}

/** One action on many downloads; the engine answers with a result for each one. */
export async function runOperation(action: "pause" | "resume" | "remove", scope: Scope, files?: Keep): Promise<Ran> {
  try {
    const reply = await api.POST("/operations", { body: { action, ...scope, ...(files === undefined ? {} : { files }) }, fetch: viaGlobal });
    return ran(reply.data as Wire);
  } catch (error) {
    return { kind: "failed", code: codeOf(error) };
  }
}

export const removeFiles = (scope: Scope, files: Keep): Promise<Ran> => runOperation("remove", scope, files);

/** Takes an operation back while the engine still keeps what it needs. */
export async function undoOperation(id: string): Promise<Saved> {
  try {
    await api.POST("/operations/{id}/reversals", { params: { path: { id } }, fetch: viaGlobal });
    return { kind: "saved" };
  } catch (error) {
    return { kind: "failed", code: codeOf(error) };
  }
}

const GOING = new Set(["running", "queued"]);

/** True when every one of these downloads is running or waits for its turn: then one key press pauses them. */
export function allGoing(ids: string[]): boolean {
  return ids.every((id) => GOING.has(store.download(id)?.state as string));
}
