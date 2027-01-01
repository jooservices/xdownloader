import type { Media } from "./detect.ts";
import { videoQualityUrl } from "../popup/media-model.ts";

export interface MediaDownloadTools {
  call<T>(method: string, path: string, body?: unknown, headers?: [string, string][]): Promise<T>;
  headersFor(item: { url: string; finalUrl: string; referrer: string; incognito: boolean }): Promise<Array<{ name: string; value: string }>>;
  captureKey(method: string, url: string, body: Uint8Array | null): Promise<string>;
  engineOrigin(): Promise<string | undefined>;
  openTab(url: string): Promise<unknown>;
}

export interface MediaPageContext {
  pageUrl: string;
  incognito: boolean;
}

/**
 * Shared media download router used by both V66 (PopupMedia) and V67 (PlayerButton):
 * direct files go to POST /captures with an Idempotency-Key; HLS/DASH streams go to
 * POST /resolutions and open the V26 quality picker in the Web UI.
 */
export async function downloadMedia(
  item: Pick<Media, "kind" | "url" | "title" | "size">,
  page: MediaPageContext,
  tools: MediaDownloadTools,
): Promise<void> {
  const headers = await tools.headersFor({
    url: item.url,
    finalUrl: item.url,
    referrer: page.pageUrl,
    incognito: page.incognito,
  });
  if (item.kind === "file") {
    const key = await tools.captureKey("GET", item.url, null);
    await tools.call(
      "POST",
      "/captures",
      {
        link: item.url,
        method: "GET",
        page: page.pageUrl,
        headers,
        size: item.size ?? null,
        name: item.title || null,
        private: page.incognito,
        force: true,
      },
      [["Idempotency-Key", key]],
    );
    return;
  }
  const created = await tools.call<{ id?: unknown }>("POST", "/resolutions", { links: [item.url], headers });
  if (typeof created?.id !== "string") throw new Error("resolution.invalid");
  const origin = await tools.engineOrigin();
  await tools.openTab(videoQualityUrl(created.id, origin));
}
