import { describe, expect, test, vi } from "vitest";
import { installSampleData } from "./sample-mode.ts";

describe("sample mode", () => {
  test("answers locally and refuses an engine address without forwarding it", async () => {
    const engineFetch = vi.fn<typeof fetch>();
    const runtime = {
      location: { origin: "http://127.0.0.1:5173" },
      fetch: engineFetch,
      SharedWorker: class {},
    };
    installSampleData(runtime);
    const requestToSample = runtime.fetch;

    const response = await requestToSample(new Request("http://127.0.0.1:5173/api/v1/downloads"));
    expect(response.ok).toBe(true);
    expect((await response.json()).items[0].name).toBe("ubuntu-24.04.3-desktop-amd64.iso");
    await expect(requestToSample(new Request("http://127.0.0.1:17480/api/v1/downloads"))).rejects.toThrow("sample mode refuses off-origin requests");
    await expect(requestToSample("/assets/file.js")).rejects.toThrow("sample mode only serves the local API");
    expect((await requestToSample("/api/v1/me/preferences")).ok).toBe(true);
    expect(engineFetch).not.toHaveBeenCalled();
    expect(runtime.SharedWorker).toBeUndefined();
  });
});
