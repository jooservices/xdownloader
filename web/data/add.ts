import { useCallback, useEffect, useState } from "react";
import { ProblemError, api } from "../api-client/index.ts";
import type { components } from "../api-client/schema.ts";
import { ifMatch } from "./if-match.ts";
import { readQueues, readRoots, useList, type Queue, type Root } from "./lists.ts";
import type { Download } from "./store.ts";

export type Probe = components["schemas"]["Probe"];
export type NewDownload = components["schemas"]["NewDownload"];
export type Probing =
  | { state: "idle" }
  | { state: "loading" }
  | { state: "ready"; probe: Probe }
  | { state: "failed"; code: string };
export type Opened = { kind: "opened" } | { kind: "failed"; code: string };
export type Added =
  | { kind: "added"; download: Download }
  | { kind: "failed"; code: string; values?: Record<string, string> };

export const WAIT_MS = 400;
export const UNREACHABLE = "engine.unreachable";

const viaGlobal = (request: Request) => globalThis.fetch(request);

function codeOf(error: unknown): string {
  return error instanceof ProblemError ? error.code : UNREACHABLE;
}

function failedOf(error: unknown): Extract<Added, { kind: "failed" }> {
  if (error instanceof ProblemError) {
    return Object.keys(error.values).length > 0
      ? { kind: "failed", code: error.code, values: error.values }
      : { kind: "failed", code: error.code };
  }
  return { kind: "failed", code: UNREACHABLE };
}

async function ask(url: string): Promise<Probing> {
  try {
    const reply = await api.POST("/probes", { body: { url }, fetch: viaGlobal });
    return reply.data === undefined ? { state: "failed", code: "answer.empty" } : { state: "ready", probe: reply.data };
  } catch (error) {
    return { state: "failed", code: codeOf(error) };
  }
}

// Asks the engine about a link 400 ms after the last key. An answer that comes after the text changed is dropped.
export function useProbe(link: string): Probing {
  const [now, setNow] = useState<{ link: string; result: Probing }>({ link: "", result: { state: "idle" } });
  useEffect(() => {
    if (link === "") {
      setNow({ link, result: { state: "idle" } });
      return undefined;
    }
    let alive = true;
    setNow({ link, result: { state: "loading" } });
    const timer = setTimeout(() => {
      void ask(link).then((result) => alive && setNow({ link, result }));
    }, WAIT_MS);
    return () => {
      alive = false;
      clearTimeout(timer);
    };
  }, [link]);
  return now.link === link ? now.result : { state: link === "" ? "idle" : "loading" };
}

// One POST /downloads with the key of the opened dialog; the same key twice makes one download.
// Tags have no field in NewDownload, so they follow in one PATCH with the revision of the answer.
export function useAdd(): (draft: NewDownload, key: string, tags?: string[]) => Promise<Added> {
  return useCallback(async (draft, key, tags = []) => {
    try {
      const reply = await api.POST("/downloads", {
        params: { header: { "Idempotency-Key": key } },
        body: draft,
        fetch: viaGlobal,
      });
      if (reply.data === undefined) {
        return { kind: "failed", code: "answer.empty" };
      }
      if (tags.length > 0) {
        await tag(reply.data, tags);
      }
      return { kind: "added", download: reply.data };
    } catch (error) {
      return failedOf(error);
    }
  }, []);
}

async function tag(download: Download, tags: string[]): Promise<void> {
  try {
    await api.PATCH("/downloads/{id}", {
      params: { path: { id: download.id }, header: { "If-Match": ifMatch(download.revision) } },
      body: { tags },
      fetch: viaGlobal,
    });
  } catch {
    // The download exists; a tag that is not saved can be added again in its settings.
  }
}

export const useRoots = (): Root[] => useList(readRoots);
export const useQueues = (): Queue[] => useList(readQueues);

// Opens the file of an earlier download in a new tab: GET /downloads/{id}/content, no new download.
export function useOpenExisting(): (id: string) => Promise<Opened> {
  return useCallback(async (id) => {
    try {
      const reply = await api.GET("/downloads/{id}/content", { params: { path: { id } }, parseAs: "blob", fetch: viaGlobal });
      globalThis.open(URL.createObjectURL(reply.data as Blob), "_blank", "noopener");
      return { kind: "opened" };
    } catch (error) {
      return failedOf(error);
    }
  }, []);
}
