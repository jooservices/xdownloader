import { ProblemError, api } from "../api-client/index.ts";
import type { components } from "../api-client/schema.ts";
import type { NewDownload, Probe } from "./add.ts";

export type BatchGroup = components["schemas"]["Group"];
export type BatchOperation = components["schemas"]["Operation"];
export type CheckedLink = components["schemas"]["LinkCheck"];
export type GroupResult = { kind: "created"; group: BatchGroup } | Failed;
export type AddBatchResult = { kind: "accepted"; operation: BatchOperation } | Failed;
export type LinkCheckResult = { kind: "checked"; links: CheckedLink[] } | Failed;
export type BatchProbe = { url: string; state: "ready"; probe: Probe } | { url: string; state: "failed"; code: string };
type Failed = { kind: "failed"; code: string };

const UNREACHABLE = "engine.unreachable";
const viaGlobal = (request: Request) => globalThis.fetch(request);

function codeOf(error: unknown): string {
  return error instanceof ProblemError ? error.code : UNREACHABLE;
}

/** Creates the empty group that the batch operation will populate. */
export async function createBatchGroup(name: string): Promise<GroupResult> {
  try {
    const reply = await api.POST("/groups", { body: { name }, fetch: viaGlobal });
    return reply.data === undefined ? { kind: "failed", code: "answer.empty" } : { kind: "created", group: reply.data };
  } catch (error) {
    return { kind: "failed", code: codeOf(error) };
  }
}

/** Adds every prepared link with one operation so per-link failures remain visible. */
export async function addBatch(links: NewDownload[]): Promise<AddBatchResult> {
  try {
    const reply = await api.POST("/operations", { body: { action: "add", links }, fetch: viaGlobal });
    return reply.data === undefined ? { kind: "failed", code: "answer.empty" } : { kind: "accepted", operation: reply.data };
  } catch (error) {
    return { kind: "failed", code: codeOf(error) };
  }
}

/** Checks each link using API requests of at most 200 links. */
export async function checkLinks(links: string[]): Promise<LinkCheckResult> {
  try {
    const checked: CheckedLink[] = [];
    for (let start = 0; start < links.length; start += 200) {
      const reply = await api.POST("/link-checks", { body: { links: links.slice(start, start + 200) }, fetch: viaGlobal });
      if (reply.data === undefined) return { kind: "failed", code: "answer.empty" };
      checked.push(...reply.data);
    }
    return { kind: "checked", links: checked };
  } catch (error) {
    return { kind: "failed", code: codeOf(error) };
  }
}

async function probeOne(url: string): Promise<BatchProbe> {
  try {
    const reply = await api.POST("/probes", { body: { url }, fetch: viaGlobal });
    return reply.data === undefined ? { url, state: "failed", code: "answer.empty" } : { url, state: "ready", probe: reply.data };
  } catch (error) {
    return { url, state: "failed", code: codeOf(error) };
  }
}

/** Gets metadata for the first 20 links without letting one failure discard the others. */
export function probeBatch(links: string[]): Promise<BatchProbe[]> {
  return Promise.all(links.slice(0, 20).map(probeOne));
}
