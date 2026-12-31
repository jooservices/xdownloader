import type { Header } from "./context.ts";

/** Who finishes a download: the app, the browser and then the app files it, or the browser alone. */
export type Route = "app" | "browser_then_file" | "browser";

type Item = chrome.downloads.DownloadItem;

/** The finished capture of a file the browser wrote; the body of `POST /captures` has no data. */
export interface FinishedInput {
  link: string;
  method: "GET";
  page: string;
  headers: Header[];
  size: number;
  name: string | null;
  private: boolean;
  finished: { path: string; size: number };
}

export function linkOf(item: Pick<Item, "url" | "finalUrl">): string {
  return item.finalUrl || item.url;
}

function protocolOf(raw: string): string | null {
  try {
    return new URL(raw).protocol;
  } catch {
    return null;
  }
}

/** True when the browser received at least one byte. */
export function hadData(item: Pick<Item, "bytesReceived">): boolean {
  return (item.bytesReceived ?? 0) > 0;
}

/** A link that works once is known by a 403 that came after the browser had data. */
export function knownOnce(item: Pick<Item, "error" | "bytesReceived">): boolean {
  return item.error === "SERVER_FORBIDDEN" && hadData(item);
}

/**
 * Decides who finishes the download. A page file (`blob:`, `data:`) and a link that works once are
 * finished by the browser and then filed by the app; asking again would fail or be impossible.
 */
export function route(item: Item, once: boolean): Route {
  const protocol = protocolOf(linkOf(item));
  if (protocol === "blob:" || protocol === "data:" || once) return "browser_then_file";
  if (item.state === "complete") return "browser";
  return protocol === "http:" || protocol === "https:" ? "app" : "browser";
}

function nameOf(path: string): string | null {
  const name = path.split(/[\\/]/).pop();
  return name === undefined || name === "" ? null : name;
}

export function finishedInput(item: Item, path: string, size: number): FinishedInput {
  return {
    link: linkOf(item),
    method: "GET",
    page: item.referrer ?? "",
    headers: [],
    size,
    name: nameOf(path),
    private: item.incognito ?? false,
    finished: { path: path.replaceAll("\\", "/"), size },
  };
}
