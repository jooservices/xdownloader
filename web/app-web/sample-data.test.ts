import { describe, expect, test } from "vitest";
import { sampleCapturePolicy, sampleDownloads, sampleProgress, sampleResponse, sampleWaiting } from "./sample-data.ts";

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
      "/api/v1/capture-policy",
      "/api/v1/captures/missed?minutes=10",
      "/api/v1/modules",
      "/api/v1/queues",
      "/api/v1/storage/roots",
      "/api/v1/lanes",
      "/api/v1/credentials",
      "/api/v1/clients",
      "/api/v1/categories",
      "/api/v1/tags",
      "/api/v1/saved-filters",
      "/api/v1/resolutions/res_sample",
    ];
    const replies = await Promise.all(paths.map((path) => sampleResponse(request(path))));
    expect(replies.map((reply) => reply.status)).toEqual(paths.map(() => 200));
    expect(await json(replies[0] as Response)).toMatchObject({ capabilities: expect.arrayContaining(["tags"]) });
    expect(await json(replies[2] as Response)).toMatchObject({ total: 15, items: expect.any(Array) });
    expect(await json(replies[3] as Response)).toMatchObject({ counts: { running: 3, completed: 5 } });
    expect(await json(replies[12] as Response)).toMatchObject([{ id: "cl_chrome", name: "Chrome", kind: "extension" }]);
    expect(await json(replies[5] as Response)).toEqual(sampleCapturePolicy);
    expect((replies[5] as Response).headers.get("ETag")).toBe('"7"');
    expect(await json(replies[6] as Response)).toMatchObject([{ name: "tai-lieu.zip", reason: "type" }]);
    expect(await json(replies[13] as Response)).toEqual(expect.arrayContaining([expect.objectContaining({ id: "cat_video", name: "Video", pattern: "{loại}/{năm}-{tháng}" })]));
    expect(await json(replies[14] as Response)).toMatchObject([{ name: "Linux", count: 3 }, { name: "3D", count: 2 }, { name: "Gia đình", count: 1 }]);
    expect(await json(replies[15] as Response)).toMatchObject([{ id: "sf_blender", name: "Từ Blender", pinned: true }]);
    expect(await json(replies[16] as Response)).toMatchObject({
      id: "res_sample",
      state: "done",
      title: "download.blender.org",
      items: expect.arrayContaining([
        expect.objectContaining({ name: "blender-5.0.1-windows-x64.msi", fits: true }),
        expect.objectContaining({ name: "blender-5.0.1.sha256", checksum: true }),
      ]),
    });
    const reader = (replies[1] as Response).body?.getReader();
    const first = await reader?.read();
    expect(new TextDecoder().decode(first?.value)).toContain("event: progress");
    await reader?.cancel();
  });

  test("V26 has four ordered media qualities and remembers the sample selection", async () => {
    const video = (await json(await sampleResponse(request("/api/v1/resolutions/res_video_sample")))) as {
      id: string;
      items: { kind: string; height: number | null; audio: string[]; subtitles: string[] }[];
    };
    expect(video.id).toBe("res_video_sample");
    expect(video.items.map((item) => item.height)).toEqual([2160, 1080, 720, 480]);
    expect(video.items.every((item) => item.kind === "media" && item.audio.includes("en") && item.subtitles.includes("vi"))).toBe(true);
    expect(await json(await sampleResponse(request("/api/v1/modules/media/settings")))).toMatchObject({
      value: { last: { height: 1080, subtitle_language: "vi", container: "mp4" } },
    });
  });

  test("answers module settings, download details and logs from the same sample rows", async () => {
    expect((await sampleResponse(request("/api/v1/modules/core/settings"))).headers.get("ETag")).toBe('"sample-1"');
    expect((await sampleResponse(request("/api/v1/modules/missing/settings"))).status).toBe(404);
    expect(await json(await sampleResponse(request("/api/v1/downloads/dl_0")))).toMatchObject({ id: "dl_0" });
    expect((await sampleResponse(request("/api/v1/downloads/missing"))).status).toBe(404);
    expect(await json(await sampleResponse(request("/api/v1/downloads/dl_3/log")))).toMatchObject({ items: [{ code: "source.refused" }] });
    expect(await json(await sampleResponse(request("/api/v1/downloads/dl_0/log")))).toMatchObject({ items: [] });
    expect(await json(await sampleResponse(request("/api/v1/downloads/missing/log")))).toMatchObject({ items: [] });
  });

  test("V20 gets archive rows and applies the selected state through PATCH", async () => {
    const files = (await json(await sampleResponse(request("/api/v1/downloads/dl_3/files")))) as { path: string; selected: boolean }[];
    expect(files.map((entry) => entry.path)).toContain("Da Lat 2/Video cong chieu.mov");
    expect(files.filter((entry) => entry.selected)).toHaveLength(2);
    const changed = (await json(await sampleResponse(new Request("http://localhost/api/v1/downloads/dl_3/files", {
      method: "PATCH",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ paths: ["Da Lat 2/Video cong chieu.mov"], selected: true }),
    })))) as { path: string; selected: boolean }[];
    expect(changed.find((entry) => entry.path.endsWith("Video cong chieu.mov"))?.selected).toBe(true);
  });

  test("V20 serves video and generic archive preview content", async () => {
    const video = await sampleResponse(request("/api/v1/downloads/dl_3/content?path=Da%20Lat%202%2FVideo.mov"));
    const file = await sampleResponse(request("/api/v1/downloads/dl_3/content?path=Da%20Lat%202%2Freadme.txt"));
    expect(video.headers.get("Content-Type")).toBe("video/quicktime");
    expect(file.headers.get("Content-Type")).toBe("application/octet-stream");
  });

  test("gives V30 the two queues and the four waiting files of the main queue, in order", async () => {
    expect(await json(await sampleResponse(request("/api/v1/queues")))).toMatchObject([
      { id: "main", name: "Chính", files_at_once: 3, per_site: 2, bytes_per_sec: null, paused: false, waiting: 4 },
      { id: "night", name: "Ban đêm", files_at_once: 6, bytes_per_sec: null },
    ]);
    const reply = (await json(await sampleResponse(request("/api/v1/downloads?filter=queue:main,state:queued&sort=place")))) as { items: { name: string; state: string; plan: { priority: number; queue: string } }[]; total: number };
    expect(reply.total).toBe(4);
    expect(reply.items.map((item) => [item.name, item.plan.priority, item.state, item.plan.queue])).toEqual([
      ["Bài giảng Giải tích 1 – Tuần 07.mp4", 1, "queued", "main"],
      ["debian-13.2.0-amd64-DVD-1.iso", 0, "queued", "main"],
      ["sintel-4k-master-frames-00001-21312.tar", 0, "queued", "main"],
      ["node-v24.11.0-x64.msi", 0, "queued", "main"],
    ]);
    expect(sampleWaiting.map((item) => item.id)).toEqual(["dl_15", "dl_16", "dl_17", "dl_18"]);
    expect(sampleDownloads.some((item) => sampleWaiting.some((one) => one.id === item.id))).toBe(false);
  });

  test("does not send writes or unknown API paths anywhere", async () => {
    expect((await sampleResponse(request("/api/v1/me/preferences", "PATCH"))).status).toBe(405);
    expect((await sampleResponse(request("/api/v1/downloads/dl_3/files", "POST"))).status).toBe(405);
    expect((await sampleResponse(request("/api/v1/unknown"))).status).toBe(404);
  });

  test("answers the remotes of V38 and the folders of the first one", async () => {
    const remotes = await json(await sampleResponse(request("/api/v1/remotes")));
    expect(remotes).toMatchObject([{ id: "rm_vnu", protocol: "ftp", path: "pub/linux" }, { protocol: "sftp" }, { protocol: "s3", bucket: "ban-dung" }, { protocol: "webdav" }]);
    expect(JSON.stringify(remotes)).not.toMatch(/password|secret/i);
    const names = async (path: string) => ((await json(await sampleResponse(request(`/api/v1/remotes/rm_vnu/entries?path=${path}`)))) as { items: { name: string }[] }).items.map((item) => item.name);
    expect(await names("pub/linux")).toEqual(["iso", "tools", "almalinux-9.6.iso", "README.txt"]);
    expect(await names("pub/linux/iso")).toEqual(["a.iso"]);
    expect(await names("pub/linux/tools")).toEqual([]);
    expect(await names("nowhere")).toEqual([]);
    expect(await json(await sampleResponse(request("/api/v1/remotes/rm_vnu/entries")))).toEqual({ items: [], next: null });
    expect(await json(await sampleResponse(request("/api/v1/remotes/rm_nas/entries?path=x")))).toEqual({ items: [], next: null });
    expect((await sampleResponse(request("/api/v1/remotes/rm_none/entries"))).status).toBe(404);
  });
});
