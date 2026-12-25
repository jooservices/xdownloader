import { describe, expect, test } from "vitest";
import { sampleDownloads, sampleProgress, sampleResponse } from "./sample-data.ts";

function request(path: string, method = "GET"): Request {
  return new Request("http://localhost" + path, { method });
}

async function json(response: Response): Promise<unknown> {
  return response.json();
}

describe("design sample data", () => {
  test("adapts the design rows to the API download and progress types", () => {
    expect(sampleDownloads).toHaveLength(15);
    expect(sampleDownloads[0]).toMatchObject({
      id: "dl_0",
      name: "ubuntu-24.04.3-desktop-amd64.iso",
      site: "releases.ubuntu.com",
      kind: "program",
      state: "running",
      plan: { connections: 3, queue: "main" },
      target: { root: "root-sample", folder: "Phần mềm" },
    });
    expect(sampleDownloads.at(8)?.state).toBe("completed");
    expect(sampleDownloads.at(10)?.failure).toMatchObject({ code: "disk.full" });
    expect(sampleProgress.find((item) => item.id === "dl_0")?.bytes_per_sec).toBeGreaterThan(0);
    expect(sampleProgress.find((item) => item.id === "dl_4")?.left_seconds).toBeNull();
    expect(sampleProgress.some((item) => item.id === "dl_8")).toBe(false);
  });

  test("answers the app's fixed API reads and keeps the event stream local", async () => {
    const paths = [
      "/api/v1/capabilities",
      "/api/v1/events",
      "/api/v1/downloads",
      "/api/v1/summary",
      "/api/v1/me/preferences",
      "/api/v1/modules",
      "/api/v1/queues",
      "/api/v1/storage/roots",
      "/api/v1/lanes",
      "/api/v1/credentials",
      "/api/v1/saved-filters",
    ];
    const replies = paths.map((path) => sampleResponse(request(path)));
    expect(replies.map((reply) => reply.status)).toEqual(paths.map(() => 200));
    expect(await json(replies[2] as Response)).toMatchObject({ total: 15, items: expect.any(Array) });
    expect(await json(replies[3] as Response)).toMatchObject({ counts: { running: 3, completed: 5 } });
    const reader = (replies[1] as Response).body?.getReader();
    const first = await reader?.read();
    expect(new TextDecoder().decode(first?.value)).toContain("event: progress");
    await reader?.cancel();
  });

  test("answers module settings, download details and logs from the same sample rows", async () => {
    expect((await sampleResponse(request("/api/v1/modules/core/settings"))).headers.get("ETag")).toBe('"sample-1"');
    expect((await sampleResponse(request("/api/v1/modules/missing/settings"))).status).toBe(404);
    expect(await json(sampleResponse(request("/api/v1/downloads/dl_0")))).toMatchObject({ id: "dl_0" });
    expect((await sampleResponse(request("/api/v1/downloads/missing"))).status).toBe(404);
    expect(await json(sampleResponse(request("/api/v1/downloads/dl_3/log")))).toMatchObject({ items: [{ code: "source.refused" }] });
    expect(await json(sampleResponse(request("/api/v1/downloads/dl_0/log")))).toMatchObject({ items: [] });
    expect(await json(sampleResponse(request("/api/v1/downloads/missing/log")))).toMatchObject({ items: [] });
  });

  test("does not send writes or unknown API paths anywhere", async () => {
    expect((await sampleResponse(request("/api/v1/me/preferences", "PATCH"))).status).toBe(405);
    expect((await sampleResponse(request("/api/v1/unknown"))).status).toBe(404);
  });
});
