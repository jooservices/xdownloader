import { describe, expect, it, vi } from "vitest";
import type { Browser } from "../browsers/index.ts";
import { watchOnce } from "./finished.ts";

type Listener = (delta: chrome.downloads.DownloadDelta) => void;

function browserWith(search: () => Promise<chrome.downloads.DownloadItem[]>) {
  let listener: Listener = () => undefined;
  const browser = {
    downloads: {
      onChanged: { addListener: (callback: Listener) => void (listener = callback) },
      search: vi.fn(search),
    },
  } as unknown as Browser;
  return { browser, emit: (delta: chrome.downloads.DownloadDelta) => listener(delta) };
}

const once = { id: 5, error: "SERVER_FORBIDDEN", bytesReceived: 3 } as chrome.downloads.DownloadItem;

async function settle(): Promise<void> {
  await new Promise<void>((resolve) => setTimeout(resolve, 20));
}

describe("watchOnce", () => {
  it("reports a 403 after data", async () => {
    const fake = browserWith(async () => [once]);
    const seen = vi.fn();
    watchOnce(fake.browser, seen);
    fake.emit({ id: 5, error: { current: "SERVER_FORBIDDEN" } });
    await settle();
    expect(seen).toHaveBeenCalledWith(once);
  });

  it.each([
    ["another error", async () => [once], { id: 5, error: { current: "NETWORK_FAILED" } }],
    ["no error change", async () => [once], { id: 5 }],
    ["a 403 before data", async () => [{ ...once, bytesReceived: 0 }], { id: 5, error: { current: "SERVER_FORBIDDEN" } }],
    ["no download found", async () => [], { id: 5, error: { current: "SERVER_FORBIDDEN" } }],
    ["a failed search", async () => Promise.reject(new Error("x")), { id: 5, error: { current: "SERVER_FORBIDDEN" } }],
  ])("ignores %s", async (_label, search, delta) => {
    const fake = browserWith(search as () => Promise<chrome.downloads.DownloadItem[]>);
    const seen = vi.fn();
    watchOnce(fake.browser, seen);
    fake.emit(delta as chrome.downloads.DownloadDelta);
    await settle();
    expect(seen).not.toHaveBeenCalled();
  });
});
