import { describe, expect, it, vi } from "vitest";
import { downloadMedia, type MediaDownloadTools } from "./route.ts";

function makeTools(overrides: Partial<MediaDownloadTools> = {}): MediaDownloadTools {
  return {
    call: vi.fn(async (_method: string, path: string) => {
      if (path === "/captures") return { id: "cap_1", state: "waiting", download_id: "dl_1", reason: null };
      if (path === "/resolutions") return { id: "res_42", state: "running", title: null, items: [], failure: null };
      throw new Error(`unexpected ${path}`);
    }),
    headersFor: vi.fn(async () => [{ name: "Referer", value: "https://download.blender.org/demo/" }]),
    captureKey: vi.fn(async () => "sha256-key"),
    engineOrigin: vi.fn(async () => "http://127.0.0.1:17480"),
    openTab: vi.fn(async () => ({ id: 9 })),
    ...overrides,
  };
}

describe("shared media download routing (reused by V66 and V67)", () => {
  it("routes a file media item to POST /captures with Idempotency-Key and headers", async () => {
    const tools = makeTools();
    await downloadMedia(
      {
        kind: "file",
        url: "https://download.blender.org/demo/bbb_1080p.mp4",
        title: "Big Buck Bunny",
        size: 120_000_000,
      },
      { pageUrl: "https://download.blender.org/demo/", incognito: false },
      tools,
    );

    expect(tools.headersFor).toHaveBeenCalledWith({
      url: "https://download.blender.org/demo/bbb_1080p.mp4",
      finalUrl: "https://download.blender.org/demo/bbb_1080p.mp4",
      referrer: "https://download.blender.org/demo/",
      incognito: false,
    });
    expect(tools.captureKey).toHaveBeenCalledWith("GET", "https://download.blender.org/demo/bbb_1080p.mp4", null);
    expect(tools.call).toHaveBeenCalledWith(
      "POST",
      "/captures",
      {
        link: "https://download.blender.org/demo/bbb_1080p.mp4",
        method: "GET",
        page: "https://download.blender.org/demo/",
        headers: [{ name: "Referer", value: "https://download.blender.org/demo/" }],
        size: 120_000_000,
        name: "Big Buck Bunny",
        private: false,
        force: true,
      },
      [["Idempotency-Key", "sha256-key"]],
    );
    expect(tools.openTab).not.toHaveBeenCalled();
  });

  it("sends null size and null name when unknown or empty", async () => {
    const tools = makeTools();
    await downloadMedia(
      { kind: "file", url: "https://download.blender.org/demo/clip.mp4", title: "" },
      { pageUrl: "https://download.blender.org/demo/", incognito: true },
      tools,
    );
    expect(tools.call).toHaveBeenCalledWith(
      "POST",
      "/captures",
      expect.objectContaining({ size: null, name: null, private: true }),
      [["Idempotency-Key", "sha256-key"]],
    );
  });

  it("routes hls and dash streams to POST /resolutions and opens V26 quality picker", async () => {
    const tools = makeTools();
    await downloadMedia(
      { kind: "hls", url: "https://download.blender.org/stream/master.m3u8", title: "master.m3u8" },
      { pageUrl: "https://download.blender.org/demo/", incognito: false },
      tools,
    );

    expect(tools.call).toHaveBeenCalledWith("POST", "/resolutions", {
      links: ["https://download.blender.org/stream/master.m3u8"],
      headers: [{ name: "Referer", value: "https://download.blender.org/demo/" }],
    });
    expect(tools.openTab).toHaveBeenCalledWith("http://127.0.0.1:17480/downloads/add/quality?id=res_42");
  });

  it("rejects when POST /resolutions returns a missing id", async () => {
    const tools = makeTools({
      call: vi.fn(async () => ({ id: 123 })),
    });
    await expect(
      downloadMedia(
        { kind: "dash", url: "https://download.blender.org/stream/manifest.mpd", title: "manifest.mpd" },
        { pageUrl: "https://download.blender.org/demo/", incognito: false },
        tools,
      ),
    ).rejects.toThrow("resolution.invalid");
  });
});
