import { captureKey } from "./key.ts";
import type { Header } from "./context.ts";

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

/**
 * Holds the download of the browser and offers its link to the engine. The browser gets the
 * download back at once when the engine or the host does not answer, or refuses; nothing is shown.
 * Returns the capture, or `null` when the browser keeps the download.
 */
export async function offerDownload(
  tools: OfferTools,
  started: Started,
  readHeaders?: () => Promise<Header[]>,
): Promise<Capture | null> {
  try {
    await tools.pause(started.id);
  } catch {
    return null;
  }
  const link = started.finalUrl ?? started.url;
  const size = started.fileSize !== undefined && started.fileSize > 0 ? started.fileSize : null;
  try {
    const input = {
      link,
      method: "GET",
      page: started.referrer ?? "",
      headers: (await readHeaders?.()) ?? [],
      size,
      name: nameOf(started.filename),
      private: started.incognito ?? false,
    };
    const key = await captureKey("GET", link, null);
    return await tools.call<Capture>("POST", "/captures", input, [["Idempotency-Key", key]]);
  } catch {
    await tools.resume(started.id).catch(() => undefined);
    return null;
  }
}
