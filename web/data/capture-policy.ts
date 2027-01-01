import { api } from "../api-client/index.ts";
import type { components } from "../api-client/schema.ts";
import type { SettingsTarget } from "./engine-settings.ts";
import { ifMatch } from "./if-match.ts";

export type CapturePolicy = components["schemas"]["CapturePolicy"];
export type CaptureMiss = components["schemas"]["CaptureMiss"];

const viaGlobal = (request: Request) => globalThis.fetch(request);

/** The capture policy is one revisioned settings resource shared with the browser extension. */
export const capturePolicyTarget: SettingsTarget = {
  key: "capture-policy",
  async read() {
    const reply = await api.GET("/capture-policy", { fetch: viaGlobal });
    return reply.data === undefined
      ? undefined
      : { value: reply.data as unknown as Record<string, unknown>, etag: reply.response.headers.get("ETag") ?? "" };
  },
  async write(etag, patch) {
    const reply = await api.PATCH("/capture-policy", {
      params: { header: { "If-Match": ifMatch(etag) } },
      body: patch,
      fetch: viaGlobal,
    });
    if (!reply.response.ok) {
      throw new Error(`engine answered ${reply.response.status}`);
    }
  },
};

/** The most recent ten minutes of extension links that were left with the browser. */
export async function readMissedCaptures(): Promise<CaptureMiss[]> {
  const reply = await api.GET("/captures/missed", { params: { query: { minutes: 10 } }, fetch: viaGlobal });
  return reply.data ?? [];
}
