import { ACCENTS, type CaptureMiss, type CapturePolicy, type Category, type Download, type Module, type Preferences, type Progress, type Queue, type Remote, type RemoteEntry, type Resolution, type Root } from "@xdownloader/data";

type State = "running" | "queued" | "paused" | "done" | "failed" | "held";
type Problem = "link_expired" | "refused" | "disk_full";
type QueueName = "Chính" | "Ban đêm";
type Row = [string, string, string, Download["kind"], number, State, number, number, number, QueueName, Problem?];

const MB = 1024 ** 2;
const GB = 1024 ** 3;
const ROOT_ID = "root-sample";
const VIDEO_ROOT = "root_video";
const MAIN_ROOT = "root_main";
const PROGRAM_ROOT = "root_program";
const LECTURE_ROOT = "root_lecture";
const QUEUE_IDS: Record<QueueName, string> = { "Chính": "main", "Ban đêm": "night" };
const rows: Row[] = [
  ["ubuntu-24.04.3-desktop-amd64.iso", "releases.ubuntu.com", "Phần mềm", "program", 5.9 * GB, "running", 0.62, 41.8, 3, "Chính"],
  ["Big Buck Bunny 2160p 60fps.mp4", "download.blender.org", "Video", "video", 642 * MB, "running", 0.34, 18.2, 2, "Chính"],
  ["blender-5.0.1-windows-x64.msi", "mirror.clarkson.edu", "Phần mềm", "program", 378 * MB, "running", 0.88, 16.4, 1, "Chính"],
  ["Ảnh cưới Đà Lạt – bản gốc (phần 2).zip", "drive.google.com", "Nén", "archive", 3.1 * GB, "failed", 0.71, 0, 1, "Chính", "link_expired"],
  ["vlc-3.0.21-win64.exe", "get.videolan.org", "Phần mềm", "program", 44 * MB, "held", 0, 0, 1, "Chính"],
  ["Bài giảng Giải tích 1 – Tuần 07.mp4", "lms.hust.edu.vn", "Video", "video", 812 * MB, "queued", 0, 0, 1, "Ban đêm"],
  ["debian-13.2.0-amd64-DVD-1.iso", "cdimage.debian.org", "Phần mềm", "program", 3.9 * GB, "queued", 0, 0, 1, "Ban đêm"],
  ["Dữ liệu dân số Việt Nam 2019.xlsx", "gso.gov.vn", "Tài liệu", "document", 12.4 * MB, "paused", 0.45, 0, 4, "Chính"],
  ["Nocturne in E-flat major, Op. 9 No. 2.flac", "musopen.org", "Nhạc", "audio", 38 * MB, "done", 1, 0, 4, "Chính"],
  ["libreoffice-25.8.3-huong-dan-su-dung.pdf", "documentation.libreoffice.org", "Tài liệu", "document", 21 * MB, "done", 1, 0, 4, "Chính"],
  ["sintel-4k-master-frames-00001-21312.tar", "media.xiph.org", "Nén", "archive", 81 * GB, "failed", 0.12, 0, 3, "Ban đêm", "disk_full"],
  ["OBS-Studio-32.0.2-Windows-x64-Installer.exe", "github.com", "Phần mềm", "program", 151 * MB, "done", 1, 0, 1, "Chính"],
  ["node-v24.11.0-x64.msi", "nodejs.org", "Phần mềm", "program", 31 * MB, "done", 1, 0, 1, "Chính"],
  ["Tears of Steel 1080p.mkv", "media.xiph.org", "Video", "video", 738 * MB, "done", 1, 0, 2, "Chính"],
  ["bao-cao-thuong-nien-2025.pdf", "intranet.congty.vn", "Tài liệu", "document", 8.7 * MB, "failed", 0, 0, 1, "Chính", "refused"],
];

const sampleCategories: Category[] = [
  { id: "cat_video", name: "Video", extensions: ["mp4", "mkv", "webm"], sites: [], root: VIDEO_ROOT, pattern: "{loại}/{năm}-{tháng}", position: 0 },
  { id: "cat_music", name: "Nhạc", extensions: ["mp3", "flac", "m4a"], sites: [], root: MAIN_ROOT, pattern: "Nhac", position: 1 },
  { id: "cat_programs", name: "Phần mềm", extensions: ["exe", "msi", "dmg", "iso"], sites: [], root: PROGRAM_ROOT, pattern: "Phan mem", position: 2 },
  { id: "cat_lectures", name: "Bài giảng", extensions: [], sites: ["lms.hust.edu.vn"], root: LECTURE_ROOT, pattern: "Hoc", position: 3 },
];

const sampleRoots: Root[] = [
  { id: ROOT_ID, path: "/downloads", free_bytes: 500 * GB, total_bytes: 1000 * GB, writable: true, default: true },
  { id: VIDEO_ROOT, path: "/volume1/Tai ve", free_bytes: 500 * GB, total_bytes: 1000 * GB, writable: true, default: false },
  { id: MAIN_ROOT, path: "/volume1", free_bytes: 500 * GB, total_bytes: 1000 * GB, writable: true, default: false },
  { id: PROGRAM_ROOT, path: "/volume1/Tai ve", free_bytes: 500 * GB, total_bytes: 1000 * GB, writable: true, default: false },
  { id: LECTURE_ROOT, path: "/volume1", free_bytes: 500 * GB, total_bytes: 1000 * GB, writable: true, default: false },
];

const sampleRemotes: Remote[] = [
  { id: "rm_vnu", name: "ftp.vnu.edu.vn", protocol: "ftp", host: "ftp.vnu.edu.vn", port: 21, user: "anonymous", path: "pub/linux", credential: null, bucket: null, region: null },
  { id: "rm_nas", name: "nas-cong-ty", protocol: "sftp", host: "nas-cong-ty", port: 22, user: "an", path: "", credential: "cr_nas", bucket: null, region: null },
  { id: "rm_s3", name: "ban-dung", protocol: "s3", host: "s3.amazonaws.com", port: 443, user: "", path: "", credential: "cr_s3", bucket: "ban-dung", region: "ap-southeast-1" },
  { id: "rm_cloud", name: "nextcloud", protocol: "webdav", host: "nextcloud", port: 443, user: "an", path: "", credential: "cr_cloud", bucket: null, region: null },
];

const remoteEntry = (path: string, folder: boolean, size: number | null, modified: string): RemoteEntry => ({ name: path.slice(path.lastIndexOf("/") + 1), path, folder, size, modified_at: `2026-${modified}T12:00:00Z` });
const remoteFolders: Record<string, RemoteEntry[]> = {
  "pub/linux": [remoteEntry("pub/linux/iso", true, null, "12-20"), remoteEntry("pub/linux/tools", true, null, "11-02"), remoteEntry("pub/linux/almalinux-9.6.iso", false, 10_200_000_000, "11-18"), remoteEntry("pub/linux/README.txt", false, 4000, "11-18")],
  "pub/linux/iso": [remoteEntry("pub/linux/iso/a.iso", false, 700 * MB, "11-18")],
  "pub/linux/tools": [],
};

function entriesReply(remote: string, url: URL): Response {
  if (!sampleRemotes.some((item) => item.id === remote)) return apiProblem("remote.missing", 404);
  const path = url.searchParams.get("path") ?? "";
  return json({ items: remote === "rm_vnu" ? remoteFolders[path] ?? [] : [], next: null });
}

function found(name: string, size: number, extra: Partial<Resolution["items"][number]> = {}): Resolution["items"][number] {
  return {
    name,
    link: `https://download.blender.org/release/${encodeURIComponent(name)}`,
    size,
    kind: "file",
    version: null,
    platform: null,
    fits: false,
    checksum: false,
    height: null,
    codec: null,
    language: null,
    fps: null,
    seconds: null,
    author: null,
    audio: [],
    subtitles: [],
    index: null,
    reason: null,
    released_at: null,
    prerelease: false,
    memory_bytes: null,
    ...extra,
  };
}

const sampleResolution: Resolution = {
  id: "res_sample",
  state: "done",
  title: "download.blender.org",
  page_url: "https://download.blender.org/release/",
  items: [
    found("blender-5.0.1-windows-x64.msi", 378_000_000, { fits: true }),
    found("blender-5.0.1-windows-x64.zip", 412_000_000),
    found("blender-5.0.1-macos-arm64.dmg", 331_000_000),
    found("blender-5.0.1-linux-x64.tar.xz", 365_000_000),
    found("blender-5.0.1.sha256", 1_000, { checksum: true }),
  ],
  failure: null,
};

const videoQualities = [
  { name: "Big Buck Bunny 2160p 60fps", height: 2160, codec: "vp9", fps: 60, size: 1_900_000_000 },
  { name: "Big Buck Bunny 1080p 60fps", height: 1080, codec: "h264", fps: 60, size: 642_000_000 },
  { name: "Big Buck Bunny 720p", height: 720, codec: "h264", fps: 30, size: 318_000_000 },
  { name: "Big Buck Bunny 480p", height: 480, codec: "h264", fps: 30, size: 164_000_000 },
] as const;

const sampleVideoResolution: Resolution = {
  id: "res_video_sample",
  state: "done",
  title: "Big Buck Bunny",
  page_url: "https://media.example.test/watch/bunny",
  items: videoQualities.map((quality) => found(quality.name, quality.size, {
    link: `https://media.example.test/watch/bunny/${quality.height}`,
    kind: "media",
    height: quality.height,
    codec: quality.codec,
    fps: quality.fps,
    seconds: 596,
    author: "Blender Foundation",
    audio: ["en", "vi"],
    subtitles: ["vi", "en"],
  })),
  failure: null,
};

function random(seed: number): () => number {
  let state = seed;
  return () => ((state = (state * 16807) % 2147483647) - 1) / 2147483646;
}

function received(size: number, share: number, count: number, seed: number): number {
  const draw = random(seed);
  let total = 0;
  for (let i = 0; i < count; i += 1) {
    const start = Math.round((size / count) * i);
    const end = Math.round((size / count) * (i + 1));
    const fraction = Math.min(1, Math.max(0, share + (draw() - 0.5) * 0.7));
    total += Math.round((end - start) * fraction);
  }
  return total;
}

function failure(problem: Problem | undefined): Download["failure"] {
  if (problem === undefined) return null;
  return problem === "disk_full"
    ? { code: "disk.full", values: { missing_bytes: "71300000000" } }
    : { code: "source.refused", values: {} };
}

function stateOf(state: State): Download["state"] {
  return state === "done" ? "completed" : state;
}

function makeDownload(row: Row, index: number): Download {
  const [name, site, folder, kind, rawSize, sourceState, share, , connections, queue, problem] = row;
  const size = Math.round(rawSize);
  const state = stateOf(sourceState);
  const added = Date.UTC(2026, 11, 22, 20 - index);
  return {
    id: "dl_" + String(index),
    name,
    site,
    url: "https://" + site + "/" + encodeURIComponent(name),
    target: { root: ROOT_ID, folder, name: null },
    kind,
    state,
    desired_state: state === "paused" ? "paused" : "running",
    hold: state === "held" ? { code: "gate.denied", values: {} } : null,
    paused_by: state === "paused" ? "user" : null,
    done: share >= 1 ? size : received(size, share, connections, index + 11),
    size,
    plan: { connections, bytes_per_sec: null, queue: QUEUE_IDS[queue], priority: 0 },
    failure: failure(problem),
    extras: { lane: null, proxy: null, credential: null, headers: [], checksum: null, in_order: false, browser_like: true, start_at: null, stop_queue_after: false, node: null, when_done: "nothing" },
    resumable: true,
    verified: state === "completed" && index % 2 === 0 ? "matched" : "unchecked",
    scan: "unchecked",
    presence: "here",
    tags: [],
    note: "",
    page_url: null,
    group: null,
    owner: "local-user",
    by: "sample",
    added_at: new Date(added).toISOString(),
    finished_at: state === "completed" ? new Date(added + 60_000).toISOString() : null,
    revision: 1,
  };
}

// The waiting order of the main queue (V30). They are answered only to the filter `queue:main`, so the counts of the other views stay as they are.
const waitingRows: Row[] = [
  ["Bài giảng Giải tích 1 – Tuần 07.mp4", "lms.hust.edu.vn", "Video", "video", 812 * MB, "queued", 0, 0, 1, "Chính"],
  ["debian-13.2.0-amd64-DVD-1.iso", "cdimage.debian.org", "Phần mềm", "program", 3.9 * GB, "queued", 0, 0, 1, "Chính"],
  ["sintel-4k-master-frames-00001-21312.tar", "media.xiph.org", "Nén", "archive", 81 * GB, "queued", 0, 0, 1, "Chính"],
  ["node-v24.11.0-x64.msi", "nodejs.org", "Phần mềm", "program", 31 * MB, "queued", 0, 0, 1, "Chính"],
];

export const sampleWaiting: Download[] = waitingRows.map((row, at) => {
  const item = makeDownload(row, rows.length + at);
  return { ...item, plan: { ...item.plan, priority: at === 0 ? 1 : 0 } };
});

const sampleEntries = rows.map((row, index) => ({ row, download: makeDownload(row, index) }));
export const sampleDownloads: Download[] = sampleEntries.map((entry) => entry.download);

export const sampleProgress: Progress[] = sampleEntries.flatMap(({ row, download }) => {
  const [, , , , rawSize, sourceState, , speedMb] = row;
  const speed = speedMb * MB;
  const size = Math.round(rawSize);
  return sourceState === "done" ? [] : [{ id: download.id, done: download.done, size, bytes_per_sec: speed, left_seconds: speed === 0 ? null : Math.round((size - download.done) / speed) }];
});

const preferences: Preferences = {
  language: "vi",
  theme: "system",
  accent: ACCENTS[0] as Preferences["accent"],
  text_size: "normal",
  speed_unit: "MB/s",
  mode: "full",
  columns: ["name", "progress", "size", "speed", "left", "added", "site"],
  toolbar: ["add", "pause_all", "resume_all", "stop_after", "schedule", "remove"],
  sound: false,
  ask_before_adding: true,
  notify_when_done: true,
  ask_before_removing: true,
};

const settings: Record<string, Record<string, unknown>> = {
  core: { connections_per_file: null, bytes_per_sec: null, speed_presets: [1_000_000, 5_000_000, null], tries: 10, longest_pause_seconds: 30, replace_slow: true, slow_file_yields: true, check_joint: true, default_root: ROOT_ID, on_existing: "ask", keep_server_date: true, partial_suffix: ".dang-tai", http2: true, http3: false, browser_like: true },
  library: { checksum: true, scan: "off", signature: true, extract: false, remove_after_days: 30 },
  torrent: { open_port: true },
  schedule: { when_done: "shut_down" },
  media: { last: { height: 1080, codec: "h264", audio_only: false, audio_language: "en", subtitle_language: "vi", container: "mp4", from: null, to: null, cover: true, skip_sponsors: false, whole_playlist: false } },
};

export const sampleCapturePolicy: CapturePolicy = {
  enabled: true,
  types: ["zip", "rar", "7z", "exe", "msi", "iso", "mp4", "mkv", "mp3", "pdf"],
  min_bytes: 512_000,
  skip_sites: ["bank.vn", "mail.google.com"],
  hidden_button_sites: [],
  bypass_key: "alt",
  private_windows: false,
  take_inline: true,
  clipboard: false,
  update_rules: true,
  site_rules: [],
  revision: 7,
};

const sampleMissedCaptures: CaptureMiss[] = [{
  at: "2026-12-31T00:02:00.000Z",
  link: "https://files.example.test/check.zip",
  page: "https://files.example.test/",
  name: "tai-lieu.zip",
  site: "files.example.test",
  reason: "type",
}];

const sampleArchiveFiles = [
  { path: "Da Lat 2", size: 3_100_000_000, selected: false, done: 0, encrypted: false },
  { path: "Da Lat 2/IMG_2041.CR3", size: 31_200_000, selected: true, done: 0, encrypted: false },
  { path: "Da Lat 2/IMG_2042.CR3", size: 30_800_000, selected: true, done: 0, encrypted: false },
  { path: "Da Lat 2/Video cong chieu.mov", size: 1_400_000_000, selected: false, done: 0, encrypted: false },
  { path: "Da Lat 2/Ghi chu.txt", size: 2_000_000, selected: false, done: 0, encrypted: false },
];

function json(body: unknown, status = 200, headers: HeadersInit = {}): Response {
  const responseHeaders = new Headers(headers);
  responseHeaders.set("Content-Type", responseHeaders.get("Content-Type") ?? "application/json");
  return new Response(JSON.stringify(body), { status, headers: responseHeaders });
}

function settingsReply(id: string): Response {
  const value = settings[id];
  if (value === undefined) return apiProblem("module.missing", 404);
  return json({ schema: {}, value }, 200, { ETag: '"sample-1"' });
}

function detailReply(id: string): Response {
  const item = sampleDownloads.find((download) => download.id === id);
  return item === undefined ? apiProblem("download.missing", 404) : json(item);
}

function logReply(id: string): Response {
  const item = sampleDownloads.find((download) => download.id === id);
  const items = item?.failure ? [{ at: item.added_at, count: 1, code: item.failure.code, values: item.failure.values }] : [];
  return json({ items, next: null });
}

function streamReply(): Response {
  const content = "event: progress\ndata: " + JSON.stringify(sampleProgress) + "\n\n";
  const stream = new ReadableStream<Uint8Array>({ start: (controller) => controller.enqueue(new TextEncoder().encode(content)) });
  return new Response(stream, { headers: { "Content-Type": "text/event-stream" } });
}

function countState(state: Download["state"]): number {
  return sampleDownloads.filter((download) => download.state === state).length;
}

function summaryReply(): Response {
  const bytesPerSec = sampleProgress.reduce((sum, item) => sum + item.bytes_per_sec, 0);
  return json({ bytes_per_sec: bytesPerSec, counts: { all: sampleDownloads.length, running: countState("running"), queued: countState("queued"), paused: countState("paused"), completed: countState("completed"), attention: countState("held") + countState("failed") } });
}

function sampleQueues(): Queue[] {
  return [
    { id: "main", name: "Chính", files_at_once: 3, per_site: 2, bytes_per_sec: null, paused: false, waiting: sampleWaiting.length, revision: 1 },
    { id: "night", name: "Ban đêm", files_at_once: 6, per_site: null, bytes_per_sec: null, paused: false, waiting: 0, revision: 1 },
  ];
}

function sampleModules(): Module[] {
  return Object.keys(settings).map((id) => ({ id, name: id, enabled: true, state: "running", needs: [], failure: null }));
}

function capabilitiesReply(): Response {
  return json({ version: "sample", api: "v1", modules: Object.keys(settings), capabilities: ["system.open", "media.streams", "files.partial", "tags"], conflicts: [], local: true, user: { name: "Sample", role: "admin" } });
}

function listReply(url: URL): Response {
  if (/(^|,)queue:main(,|$)/.test(url.searchParams.get("filter") ?? "")) {
    return json({ items: sampleWaiting, next: null, total: sampleWaiting.length });
  }
  return json({ items: sampleDownloads, next: null, total: sampleDownloads.length });
}

function apiProblem(code: string, status: number): Response {
  return json({ type: "about:blank", status, code, values: {}, request_id: "sample" }, status, { "Content-Type": "application/problem+json" });
}

const fixedRoutes: Record<string, (url: URL) => Response> = {
  "/api/v1/capabilities": capabilitiesReply,
  "/api/v1/events": streamReply,
  "/api/v1/downloads": listReply,
  "/api/v1/summary": summaryReply,
  "/api/v1/me/preferences": () => json(preferences),
  "/api/v1/capture-policy": () => json(sampleCapturePolicy, 200, { ETag: `"${String(sampleCapturePolicy.revision)}"` }),
  "/api/v1/captures/missed": () => json(sampleMissedCaptures),
  "/api/v1/modules": () => json(sampleModules()),
  "/api/v1/queues": () => json(sampleQueues()),
  "/api/v1/storage/roots": () => json(sampleRoots),
  "/api/v1/lanes": () => json([]),
  "/api/v1/credentials": () => json([]),
  "/api/v1/clients": () => json([{ id: "cl_chrome", name: "Chrome", kind: "extension", role: "member", scope: "add_only", created_at: "2026-12-22T20:00:00Z", last_used_at: "2026-12-22T20:30:00Z" }]),
  "/api/v1/categories": () => json(sampleCategories),
  "/api/v1/remotes": () => json(sampleRemotes),
  "/api/v1/tags": () => json([{ name: "Linux", count: 3 }, { name: "3D", count: 2 }, { name: "Gia đình", count: 1 }]),
  "/api/v1/saved-filters": () => json([{ id: "sf_blender", name: "Từ Blender", filter: "site:blender.org", pinned: true }]),
  "/api/v1/resolutions/res_sample": () => json(sampleResolution),
  "/api/v1/resolutions/res_video_sample": () => json(sampleVideoResolution),
};

function archiveFilesResponse(request: Request, path: string): Response | Promise<Response> | undefined {
  if (path !== "/api/v1/downloads/dl_3/files") return undefined;
  if (request.method === "PATCH") {
    return request.json().then((raw) => {
      const body = raw as { paths: string[]; selected: boolean };
      return json(sampleArchiveFiles.map((entry) => (body.paths.includes(entry.path) ? { ...entry, selected: body.selected } : entry)));
    });
  }
  return request.method === "GET" ? json(sampleArchiveFiles) : undefined;
}

function contentResponse(url: URL): Response | undefined {
  if (!/^\/api\/v1\/downloads\/[^/]+\/content$/.test(url.pathname)) return undefined;
  const type = url.searchParams.get("path")?.endsWith(".mov") ? "video/quicktime" : "application/octet-stream";
  return new Response(new Uint8Array(), { headers: { "Content-Type": type, "Accept-Ranges": "bytes" } });
}

function dynamicSampleResponse(url: URL): Response | undefined {
  const moduleId = /^\/api\/v1\/modules\/([^/]+)\/settings$/.exec(url.pathname)?.[1];
  if (moduleId !== undefined) return settingsReply(moduleId);
  const logId = /^\/api\/v1\/downloads\/([^/]+)\/log$/.exec(url.pathname)?.[1];
  if (logId !== undefined) return logReply(logId);
  const remoteId = /^\/api\/v1\/remotes\/([^/]+)\/entries$/.exec(url.pathname)?.[1];
  if (remoteId !== undefined) return entriesReply(remoteId, url);
  const downloadId = /^\/api\/v1\/downloads\/([^/]+)$/.exec(url.pathname)?.[1];
  return downloadId === undefined ? undefined : detailReply(downloadId);
}

/** Answers API reads locally with the sample values from the design file. */
export function sampleResponse(request: Request): Response | Promise<Response> {
  const url = new URL(request.url);
  const files = archiveFilesResponse(request, url.pathname);
  if (files !== undefined) return files;
  if (request.method !== "GET") return new Response(null, { status: 405 });
  const fixed = fixedRoutes[url.pathname];
  if (fixed !== undefined) return fixed(url);
  return contentResponse(url) ?? dynamicSampleResponse(url) ?? new Response(null, { status: 404 });
}
