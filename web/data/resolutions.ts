import { useCallback, useEffect, useState } from "react";
import { ProblemError, api } from "../api-client/index.ts";
import type { components } from "../api-client/schema.ts";
import type { NewDownload } from "./add.ts";

export type Resolution = components["schemas"]["Resolution"];
export type Found = components["schemas"]["Found"];
export type ResolutionResult = { state: "loading" } | { state: "ready"; resolution: Resolution } | { state: "failed"; code: string };
export type AddFilesResult = { state: "accepted"; id: string } | { state: "failed"; code: string };

const POLL_MS = 1000;
const UNREACHABLE = "engine.unreachable";
const viaGlobal = (request: Request) => globalThis.fetch(request);

function codeOf(error: unknown): string {
  return error instanceof ProblemError ? error.code : UNREACHABLE;
}

export async function readResolution(id: string): Promise<ResolutionResult> {
  try {
    const reply = await api.GET("/resolutions/{id}", { params: { path: { id } }, fetch: viaGlobal });
    return reply.data === undefined ? { state: "failed", code: "answer.empty" } : { state: "ready", resolution: reply.data };
  } catch (error) {
    return { state: "failed", code: codeOf(error) };
  }
}

/** Reads once, then checks a running resolution until the engine finishes it. */
export function useResolution(id: string): ResolutionResult {
  const [current, setCurrent] = useState<{ id: string; result: ResolutionResult }>({ id: "", result: { state: "loading" } });

  useEffect(() => {
    let alive = true;
    let timer: ReturnType<typeof setTimeout> | undefined;

    async function refresh() {
      const result = id === "" ? { state: "failed", code: "resolution.missing" } as const : await readResolution(id);
      if (!alive) return;
      setCurrent({ id, result });
      if (result.state === "ready" && result.resolution.state === "running") timer = setTimeout(refresh, POLL_MS);
    }

    void refresh();
    return () => {
      alive = false;
      if (timer !== undefined) clearTimeout(timer);
    };
  }, [id]);

  return current.id === id ? current.result : { state: "loading" };
}

/** Asks the engine to look at one link; the answer is only its id, the reading goes on with readResolution. */
export async function startResolution(url: string): Promise<AddFilesResult> {
  try {
    const reply = await api.POST("/resolutions", { body: { links: [url] }, fetch: viaGlobal });
    return reply.data === undefined ? { state: "failed", code: "answer.empty" } : { state: "accepted", id: reply.data.id };
  } catch (error) {
    return { state: "failed", code: codeOf(error) };
  }
}

async function addResolvedFiles(links: NewDownload[]): Promise<AddFilesResult> {
  try {
    const reply = await api.POST("/operations", { body: { action: "add", links }, fetch: viaGlobal });
    return reply.data === undefined ? { state: "failed", code: "answer.empty" } : { state: "accepted", id: reply.data.id };
  } catch (error) {
    return { state: "failed", code: codeOf(error) };
  }
}

export function useAddResolvedFiles(): (links: NewDownload[]) => Promise<AddFilesResult> {
  return useCallback(addResolvedFiles, []);
}
