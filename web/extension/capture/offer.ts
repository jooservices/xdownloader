import { captureKey } from "./key.ts";
import type { RequestContext } from "./context.ts";

/** What the extension knows of a download that the browser has started. */
export interface Started {
  id: number;
  url: string;
  finalUrl?: string;
  referrer?: string;
  filename?: string;
  fileSize?: number;
  incognito?: boolean;
}

/** The answer of `POST /captures`. */
export interface Capture {
  id: string;
  state: "waiting" | "receiving" | "refused";
  download_id: string | null;
  reason: string | null;
}

/** What the offer needs of the browser and of the engine. */
export interface OfferTools {
  call<T>(method: string, path: string, body?: unknown, headers?: [string, string][]): Promise<T>;
  pause(id: number): Promise<void>;
  resume(id: number): Promise<void>;
}

function nameOf(filename: string | undefined): string | null {
  const name = (filename ?? "").split(/[\\/]/).pop();
  return name === undefined || name === "" ? null : name;
}

function inputFor(started: Started, context: RequestContext | undefined) {
  return {
    link: started.finalUrl ?? started.url,
    method: "GET",
    page: started.referrer ?? "",
    headers: context?.headers ?? [],
    size: started.fileSize !== undefined && started.fileSize > 0 ? started.fileSize : null,
    name: nameOf(started.filename),
    private: started.incognito ?? false,
    ...(context?.proxy === undefined ? {} : { proxy: context.proxy }),
  };
}

async function resumeInBrowser(tools: OfferTools, id: number): Promise<null> {
  await tools.resume(id).catch(() => undefined);
  return null;
}

/**
 * Holds the download of the browser and offers its link to the engine. The browser gets the
 * download back at once when the engine or the host does not answer, or refuses; nothing is shown.
 * Returns the capture, or `null` when the browser keeps the download.
 */
export async function offerDownload(
  tools: OfferTools,
  started: Started,
  readContext?: () => Promise<RequestContext>,
): Promise<Capture | null> {
  try {
    await tools.pause(started.id);
  } catch {
    return null;
  }
  try {
    const context = await readContext?.();
    if (context?.proxy === "unknown") return resumeInBrowser(tools, started.id);
    const input = inputFor(started, context);
    const key = await captureKey("GET", input.link, null);
    return await tools.call<Capture>("POST", "/captures", input, [["Idempotency-Key", key]]);
  } catch {
    return resumeInBrowser(tools, started.id);
  }
}
