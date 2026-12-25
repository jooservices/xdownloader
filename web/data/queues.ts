import { useEffect, useMemo, useState } from "react";
import { ProblemError, api } from "../api-client/index.ts";
import type { components } from "../api-client/schema.ts";
import { useConnection } from "./hooks.ts";
import { ifMatch } from "./if-match.ts";
import { readQueues, type Queue } from "./lists.ts";
import type { Saved } from "./store.ts";

export type QueueInput = components["schemas"]["QueueInput"];
export type Board = { status: "loading" | "ready" | "failed"; queues: Queue[]; reload(): void };

const viaGlobal = (request: Request) => globalThis.fetch(request);

/** A refusal of the engine is a Problem that the client throws; the old revision is a conflict, the rest is a code. */
async function run(job: () => Promise<{ response: Response }>): Promise<Saved> {
  try {
    const reply = await job();
    return reply.response.ok ? { kind: "saved" } : { kind: "failed", code: "answer.empty" };
  } catch (error) {
    if (error instanceof ProblemError) {
      return error.status === 412 ? { kind: "conflict" } : { kind: "failed", code: error.code };
    }
    return { kind: "failed", code: "engine.unreachable" };
  }
}

/** POST /queues. */
export const createQueue = (body: QueueInput): Promise<Saved> => run(() => api.POST("/queues", { body, fetch: viaGlobal }));

/** DELETE /queues/{id}; its downloads move to the main queue. */
export const removeQueue = (id: string): Promise<Saved> => run(() => api.DELETE("/queues/{id}", { params: { path: { id } }, fetch: viaGlobal }));

/** PUT /queues/{id}/order with the revision the user saw; the downloads named go first, in this order. */
export const putQueueOrder = (queue: Queue, ids: string[]): Promise<Saved> =>
  run(() => api.PUT("/queues/{id}/order", { params: { path: { id: queue.id }, header: { "If-Match": ifMatch(queue.revision) } }, body: { ids }, fetch: viaGlobal }));

/** The queues of the engine: read when the connection opens, and again on `reload`. */
export function useQueueBoard(): Board {
  const open = useConnection().state === "open";
  const [epoch, setEpoch] = useState(0);
  const [read, setRead] = useState<{ status: Board["status"]; queues: Queue[] }>({ status: "loading", queues: [] });
  useEffect(() => {
    if (!open) {
      return;
    }
    let alive = true;
    readQueues().then(
      (queues) => alive && setRead({ status: "ready", queues }),
      () => alive && setRead((now) => ({ ...now, status: "failed" })),
    );
    return () => void (alive = false);
  }, [open, epoch]);
  return useMemo(() => ({ ...read, reload: () => setEpoch((n) => n + 1) }), [read]);
}
