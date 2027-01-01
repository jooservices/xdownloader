// @vitest-environment happy-dom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import "@testing-library/jest-dom/vitest";
import axe from "axe-core";
import { act } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { BridgeError } from "../bridge/port.ts";
import { PAGE_QUERY } from "../capture/menus.ts";
import { DEFAULT_POLICY, type CapturePolicy } from "../capture/policy.ts";
import { TAB_MEDIA_QUERY } from "../media/tabs.ts";
import type { PopupMediaItem } from "./media-model.ts";
import { PopupMedia } from "./PopupMedia.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const mocks = vi.hoisted(() => ({
  call: vi.fn(),
  headersFor: vi.fn(),
  captureKey: vi.fn(),
}));

vi.mock("../bridge/port.ts", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../bridge/port.ts")>()),
  call: mocks.call,
}));
vi.mock("../capture/context.ts", () => ({ headersFor: mocks.headersFor }));
vi.mock("../capture/key.ts", () => ({ captureKey: mocks.captureKey }));

const SAMPLE_MEDIA: PopupMediaItem[] = [
  { kind: "file", url: "https://media.xiph.org/tearsofsteel/1080p.mp4", title: "Tears of Steel", height: 1080, size: 738_000_000, protected: false },
  { kind: "file", url: "https://media.xiph.org/tearsofsteel/trailer.mp4", title: "Tears of Steel, trailer", height: 720, size: 41_000_000, protected: false },
  { kind: "file", url: "https://media.xiph.org/tearsofsteel/score.flac", title: "score.flac", size: 212_000_000, protected: false, audio: true },
];

let policy: CapturePolicy;
let capabilities: string[] | null;
let bgMedia: PopupMediaItem[];
let domMedia: PopupMediaItem[];
let pageImages: Array<{ url: string; alt?: string }>;
let failRequests: boolean;
let hangRequests: boolean;
let healthFailure: unknown;
let captureFailure: unknown;
let resolutionFailure: unknown;
let resolutionBody: unknown;
let patchFailure: unknown;
let invalidPatch: boolean;
let tabsPerm: boolean;
let requestTabsPerm: boolean;
let deferRequests: boolean;
let deferredResolvers: Array<() => void>;

let chromeApi: {
  i18n: { getUILanguage: () => string };
  tabs: {
    query: ReturnType<typeof vi.fn>;
    create: ReturnType<typeof vi.fn>;
    sendMessage: ReturnType<typeof vi.fn>;
  };
  runtime: { sendMessage: ReturnType<typeof vi.fn> };
  permissions: {
    contains: ReturnType<typeof vi.fn>;
    request: ReturnType<typeof vi.fn>;
  };
};

function getReply(path: string): unknown {
  if (path === "/capture-policy") return policy;
  if (path === "/capabilities") return capabilities === null ? { capabilities: "bad" } : { capabilities };
  if (path === "/health") {
    if (healthFailure !== undefined) throw healthFailure;
    return { status: "ok" };
  }
  throw new Error(`unexpected GET ${path}`);
}

function patchReply(path: string, body?: unknown): unknown {
  if (path !== "/capture-policy") throw new Error(`unexpected PATCH ${path}`);
  if (patchFailure !== undefined) throw patchFailure;
  if (invalidPatch) return { revision: "bad" };
  policy = { ...policy, ...(body as Partial<CapturePolicy>), revision: policy.revision + 1 };
  return policy;
}

function postReply(path: string): unknown {
  if (path === "/captures") {
    if (captureFailure !== undefined) throw captureFailure;
    return { id: "cap_1", state: "waiting", download_id: "dl_1", reason: null };
  }
  if (path === "/resolutions") {
    if (resolutionFailure !== undefined) throw resolutionFailure;
    return resolutionBody;
  }
  if (path === "/link-checks") return [];
  throw new Error(`unexpected POST ${path}`);
}

function replyFor(method: string, path: string, body?: unknown): unknown {
  if (failRequests) throw new BridgeError("engine.not_started");
  if (hangRequests) return new Promise<never>(() => undefined);
  if (method === "GET") return getReply(path);
  if (method === "PATCH") return patchReply(path, body);
  if (method === "POST") return postReply(path);
  throw new Error(`unexpected ${method} ${path}`);
}

beforeEach(() => {
  policy = { ...DEFAULT_POLICY, skip_sites: [], revision: 7 };
  capabilities = ["media.streams"];
  bgMedia = SAMPLE_MEDIA;
  domMedia = [];
  pageImages = Array.from({ length: 48 }, (_, index) => ({ url: `https://media.xiph.org/img/${index + 1}.jpg` }));
  failRequests = false;
  hangRequests = false;
  healthFailure = undefined;
  captureFailure = undefined;
  resolutionFailure = undefined;
  resolutionBody = { id: "res_42", state: "running", title: null, items: [], failure: null };
  patchFailure = undefined;
  invalidPatch = false;
  tabsPerm = true;
  requestTabsPerm = true;
  deferRequests = false;
  deferredResolvers = [];

  mocks.call.mockImplementation(async (method: string, path: string, body?: unknown) => {
    if (deferRequests) return new Promise((resolve) => deferredResolvers.push(() => resolve(replyFor(method, path, body))));
    return replyFor(method, path, body);
  });
  mocks.headersFor.mockResolvedValue([{ name: "Referer", value: "https://media.xiph.org/" }]);
  mocks.captureKey.mockResolvedValue("sha256-key");

  chromeApi = {
    i18n: { getUILanguage: () => "vi" },
    tabs: {
      query: vi.fn(async (query?: { active?: boolean }) =>
        query?.active
          ? [{ id: 4, url: "https://media.xiph.org/tearsofsteel/", incognito: false }]
          : [
              { id: 4, url: "https://media.xiph.org/tearsofsteel/", incognito: false },
              { id: 5, url: "https://example.org/files", incognito: false },
            ],
      ),
      create: vi.fn(async () => ({ id: 9 })),
      sendMessage: vi.fn(async (_tabId: number, query: { type?: string; what?: string }) => {
        if (query.type === PAGE_QUERY && query.what === "images") return { images: pageImages, title: "Tears of Steel" };
        if (query.type === PAGE_QUERY && query.what === "media") return { media: domMedia };
        if (query.type === PAGE_QUERY && query.what === "html") return { html: "<html><body><a href='https://media.xiph.org/a.zip'>a</a></body></html>" };
        return {};
      }),
    },
    runtime: {
      sendMessage: vi.fn(async (message: { type?: string }) => {
        if (message.type === TAB_MEDIA_QUERY) return { media: bgMedia };
        if (message.type === "engine-origin") return { origin: "http://127.0.0.1:17480" };
        return undefined;
      }),
    },
    permissions: {
      contains: vi.fn(async () => tabsPerm),
      request: vi.fn(async () => requestTabsPerm),
    },
  };
  vi.stubGlobal("chrome", chromeApi);
  vi.stubGlobal("matchMedia", vi.fn(() => ({ matches: false, addEventListener: vi.fn(), removeEventListener: vi.fn() })));
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.clearAllMocks();
});

async function ready(): Promise<void> {
  await screen.findByText("Tears of Steel");
}

describe("V66 PopupMedia", () => {
  it("AC1 & AC2 renders the designed media list, images row, and footer buttons with title, quality, and size", async () => {
    render(<PopupMedia />);
    await ready();

    expect(screen.getByRole("heading", { level: 1, name: "xDownloader" })).toBeInTheDocument();
    expect(screen.getByRole("switch", { name: "Bắt link trên trang này" })).toHaveAttribute("aria-checked", "true");
    expect(screen.getByRole("heading", { level: 2, name: "3 media trên trang này" })).toBeInTheDocument();

    const rows = screen.getAllByRole("listitem");
    expect(rows).toHaveLength(3);
    expect(rows[0]).toHaveTextContent("Tears of Steel1080p · 738 MBTải");
    expect(rows[1]).toHaveTextContent("Tears of Steel, trailer720p · 41 MBTải");
    expect(rows[2]).toHaveTextContent("score.flac212 MBTải");

    expect(screen.getByText("48 ảnh, gồm cả bộ sưu tập")).toBeInTheDocument();
    expect(screen.getByText("Cuộn hết trang để thấy thêm")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Chọn ảnh" })).toBeEnabled();
    expect(screen.getByRole("button", { name: "Mọi link trên trang" })).toBeEnabled();
    expect(screen.getByRole("button", { name: "Từ mọi tab" })).toBeEnabled();
  });

  it("downloads file media through POST /captures with Idempotency-Key and handles empty title/size", async () => {
    bgMedia = [
      ...SAMPLE_MEDIA,
      { kind: "file", url: "https://media.xiph.org/raw.mp4", title: "", protected: false },
    ];
    render(<PopupMedia />);
    await ready();

    fireEvent.click(screen.getByRole("button", { name: "Tải Tears of Steel" }));
    await waitFor(() =>
      expect(mocks.call).toHaveBeenCalledWith(
        "POST",
        "/captures",
        {
          link: "https://media.xiph.org/tearsofsteel/1080p.mp4",
          method: "GET",
          page: "https://media.xiph.org/tearsofsteel/",
          headers: [{ name: "Referer", value: "https://media.xiph.org/" }],
          size: 738_000_000,
          name: "Tears of Steel",
          private: false,
          force: true,
        },
        [["Idempotency-Key", "sha256-key"]],
      ),
    );

    fireEvent.click(screen.getByRole("button", { name: "Tải" }));
    await waitFor(() =>
      expect(mocks.call).toHaveBeenCalledWith(
        "POST",
        "/captures",
        expect.objectContaining({ link: "https://media.xiph.org/raw.mp4", size: null, name: null }),
        [["Idempotency-Key", "sha256-key"]],
      ),
    );
  });

  it("downloads HLS and DASH streams via POST /resolutions and opens V26 when media.streams is available", async () => {
    bgMedia = [
      { kind: "hls", url: "https://media.xiph.org/live/master.m3u8", title: "Live stream", protected: false },
      { kind: "dash", url: "https://media.xiph.org/vod/manifest.mpd", title: "VOD stream", protected: false },
    ];
    render(<PopupMedia />);
    await screen.findByText("Live stream");

    fireEvent.click(screen.getByRole("button", { name: "Tải Live stream" }));

    await waitFor(() =>
      expect(mocks.call).toHaveBeenCalledWith("POST", "/resolutions", {
        links: ["https://media.xiph.org/live/master.m3u8"],
        headers: [{ name: "Referer", value: "https://media.xiph.org/" }],
      }),
    );
    await waitFor(() =>
      expect(chromeApi.tabs.create).toHaveBeenCalledWith({
        url: "http://127.0.0.1:17480/downloads/add/quality?id=res_42",
      }),
    );
  });

  it("shows unsupported message without a button for HLS/DASH when media.streams capability is missing", async () => {
    capabilities = ["system.open"];
    bgMedia = [
      { kind: "hls", url: "https://media.xiph.org/live/master.m3u8", title: "Live stream", protected: false },
      { kind: "dash", url: "https://media.xiph.org/vod/manifest.mpd", title: "VOD stream", protected: false },
    ];
    render(<PopupMedia />);
    await screen.findByText("Live stream");

    expect(screen.getAllByText("Chưa hỗ trợ loại video này")).toHaveLength(2);
    expect(screen.queryByRole("button", { name: "Tải Live stream" })).not.toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Tải VOD stream" })).not.toBeInTheDocument();
  });

  it("shows protected message without a button for DRM-protected media", async () => {
    bgMedia = [
      { kind: "dash", url: "https://media.xiph.org/drm/manifest.mpd", title: "Protected Movie", protected: true },
    ];
    render(<PopupMedia />);
    await screen.findByText("Protected Movie");

    expect(screen.getByText("Video có bảo vệ, không tải được")).toBeInTheDocument();
    expect(screen.queryByRole("button", { name: "Tải Protected Movie" })).not.toBeInTheDocument();
  });

  it("runs Chọn ảnh, Mọi link trên trang, and Từ mọi tab through POST /resolutions and opens V24", async () => {
    render(<PopupMedia />);
    await ready();

    fireEvent.click(screen.getByRole("button", { name: "Chọn ảnh" }));
    await waitFor(() =>
      expect(chromeApi.tabs.create).toHaveBeenCalledWith({
        url: "http://127.0.0.1:17480/downloads/add/files?id=res_42",
      }),
    );

    chromeApi.tabs.create.mockClear();
    fireEvent.click(screen.getByRole("button", { name: "Mọi link trên trang" }));
    await waitFor(() =>
      expect(chromeApi.tabs.create).toHaveBeenCalledWith({
        url: "http://127.0.0.1:17480/downloads/add/files?id=res_42",
      }),
    );

    chromeApi.tabs.create.mockClear();
    fireEvent.click(screen.getByRole("button", { name: "Từ mọi tab" }));
    await waitFor(() =>
      expect(mocks.call).toHaveBeenCalledWith("POST", "/resolutions", {
        links: ["https://media.xiph.org/tearsofsteel/", "https://example.org/files"],
      }),
    );
    await waitFor(() =>
      expect(chromeApi.tabs.create).toHaveBeenCalledWith({
        url: "http://127.0.0.1:17480/downloads/add/files?id=res_42",
      }),
    );
  });

  it("switches to offline when a collection call fails with engine_off and stays online on generic failure", async () => {
    render(<PopupMedia />);
    await ready();

    resolutionFailure = new Error("link.invalid");
    fireEvent.click(screen.getByRole("button", { name: "Mọi link trên trang" }));
    await waitFor(() => expect(screen.getByRole("alert")).toHaveTextContent("Không gửi được link tới app"));

    resolutionFailure = new BridgeError("engine.not_started");
    fireEvent.click(screen.getByRole("button", { name: "Mọi link trên trang" }));
    await waitFor(() => expect(screen.getByRole("alert")).toHaveTextContent("Không thể kết nối tới app"));
  });

  it("toggles per-site capture through PATCH /capture-policy with If-Match", async () => {
    render(<PopupMedia />);
    await ready();

    const toggle = screen.getByRole("switch", { name: "Bắt link trên trang này" });
    fireEvent.click(toggle);

    await waitFor(() =>
      expect(mocks.call).toHaveBeenCalledWith(
        "PATCH",
        "/capture-policy",
        { skip_sites: ["media.xiph.org"] },
        [["If-Match", '"7"']],
      ),
    );
    await waitFor(() => expect(toggle).toHaveAttribute("aria-checked", "false"));
  });

  it("AC3 reports unreachable app after 5 seconds, disables engine controls, keeps Mở app active and preserves list", async () => {
    vi.useFakeTimers();
    render(<PopupMedia />);
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(screen.getByText("Tears of Steel")).toBeInTheDocument();

    failRequests = true;
    await act(async () => {
      await vi.advanceTimersByTimeAsync(5_000);
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(screen.getByRole("alert")).toHaveTextContent("Không thể kết nối tới app");
    expect(screen.getByText("Tears of Steel")).toBeInTheDocument();
    expect(screen.getByRole("switch", { name: "Bắt link trên trang này" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Tải Tears of Steel" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Chọn ảnh" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Mọi link trên trang" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Từ mọi tab" })).toBeDisabled();
    expect(screen.getByRole("button", { name: "Mở app" })).toBeEnabled();

    failRequests = false;
    fireEvent.click(screen.getByRole("button", { name: "Mở app" }));
    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
      await Promise.resolve();
    });
    expect(chromeApi.tabs.create).toHaveBeenCalledWith({ url: "http://127.0.0.1:17480/" });
  }, 15_000);

  it("AC4 passes axe WCAG 2.2 AA with zero violations and supports English singular, plural, and empty states", async () => {
    chromeApi.i18n.getUILanguage = () => "en-US";
    const view = render(<PopupMedia />);
    await ready();

    expect(screen.getByRole("heading", { level: 2, name: "3 media files on this page" })).toBeInTheDocument();
    expect(screen.getByText("48 images, albums included")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Choose" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "All links here" })).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "From all tabs" })).toBeInTheDocument();

    const report = await axe.run(document.body, {
      runOnly: { type: "tag", values: ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa"] },
    });
    expect(report.violations).toEqual([]);
    view.unmount();

    bgMedia = [SAMPLE_MEDIA[0]!];
    pageImages = [{ url: "https://media.xiph.org/one.jpg" }];
    const single = render(<PopupMedia />);
    await screen.findByRole("heading", { level: 2, name: "1 media file on this page" });
    expect(screen.getByText("1 image, albums included")).toBeInTheDocument();
    single.unmount();

    bgMedia = [];
    pageImages = [];
    render(<PopupMedia />);
    await screen.findByText("No media found on this page");
    expect(screen.queryByRole("button", { name: "Choose" })).not.toBeInTheDocument();
  });

  it("handles errors gracefully on capture, stream resolution, policy conflicts, open app, and tab messaging failures", async () => {
    render(<PopupMedia />);
    await ready();

    captureFailure = new Error("capture.refused");
    fireEvent.click(screen.getByRole("button", { name: "Tải Tears of Steel" }));
    await waitFor(() => expect(screen.getByRole("alert")).toHaveTextContent("Không bắt đầu tải được"));

    captureFailure = new BridgeError("engine.not_started");
    fireEvent.click(screen.getByRole("button", { name: "Tải Tears of Steel" }));
    await waitFor(() => expect(screen.getByRole("alert")).toHaveTextContent("Không thể kết nối tới app"));

    healthFailure = new Error("health failed");
    fireEvent.click(screen.getByRole("button", { name: "Mở app" }));
    await waitFor(() => expect(screen.getByRole("alert")).toHaveTextContent("Không thể kết nối tới app"));
  });

  it("handles stream resolution errors, policy errors, denied tabs permission, and missing origin", async () => {
    bgMedia = [{ kind: "hls", url: "https://media.xiph.org/live.m3u8", title: "Live", protected: false }];
    tabsPerm = false;
    requestTabsPerm = false;
    render(<PopupMedia />);
    await screen.findByText("Live");

    resolutionBody = {};
    fireEvent.click(screen.getByRole("button", { name: "Tải Live" }));
    await waitFor(() => expect(screen.getByRole("alert")).toHaveTextContent("Không bắt đầu tải được"));

    fireEvent.click(screen.getByRole("button", { name: "Từ mọi tab" }));
    await waitFor(() => expect(screen.getByRole("alert")).toHaveTextContent("Cần quyền xem danh sách tab để lấy link từ mọi tab"));

    patchFailure = new Error("revision.old");
    fireEvent.click(screen.getByRole("switch", { name: "Bắt link trên trang này" }));
    await waitFor(() => expect(screen.getByRole("alert")).toHaveTextContent("Cài đặt đã thay đổi. Hãy thử lại."));

    patchFailure = undefined;
    invalidPatch = true;
    fireEvent.click(screen.getByRole("switch", { name: "Bắt link trên trang này" }));
    await waitFor(() => expect(screen.getByRole("alert")).toHaveTextContent("Không lưu được thay đổi"));

    invalidPatch = false;
    patchFailure = new BridgeError("engine.not_started");
    fireEvent.click(screen.getByRole("switch", { name: "Bắt link trên trang này" }));
    await waitFor(() => expect(screen.getByRole("alert")).toHaveTextContent("Không thể kết nối tới app"));

    chromeApi.runtime.sendMessage.mockResolvedValue(undefined);
    fireEvent.click(screen.getByRole("button", { name: "Mở app" }));
    await waitFor(() => expect(screen.getByRole("alert")).toHaveTextContent("Không thể kết nối tới app"));
  });

  it("times out hanging engine requests, handles unmount during refresh, and copes with missing/failing tab APIs", async () => {
    deferRequests = true;
    const deferred = render(<PopupMedia />);
    await waitFor(() => expect(deferredResolvers).toHaveLength(2));
    deferred.unmount();
    await act(async () => {
      deferredResolvers.forEach((resolve) => resolve());
      await Promise.resolve();
      await Promise.resolve();
    });
    deferRequests = false;

    chromeApi.runtime.sendMessage.mockRejectedValue(new Error("no bg"));
    chromeApi.tabs.sendMessage.mockRejectedValue(new Error("no content"));
    const failing = render(<PopupMedia />);
    await screen.findByText("Không thấy media nào trên trang này");
    failing.unmount();

    vi.useFakeTimers();
    hangRequests = true;
    const hanging = render(<PopupMedia />);
    await act(async () => vi.advanceTimersByTimeAsync(5_000));
    expect(screen.getByRole("alert")).toHaveTextContent("Không thể kết nối tới app");
    expect(screen.getByRole("button", { name: "Mở app" })).toBeEnabled();
    hanging.unmount();

    vi.useRealTimers();
    hangRequests = false;
    capabilities = null;
    chromeApi.tabs.query.mockResolvedValue([]);
    const noCap = render(<PopupMedia />);
    await screen.findByRole("alert");
    expect(screen.getByRole("switch", { name: "Bắt link trên trang này" })).toBeDisabled();
    noCap.unmount();

    capabilities = ["media.streams"];
    bgMedia = [];
    chromeApi.tabs.query.mockImplementation(async (query?: { active?: boolean }) =>
      query?.active ? [] : [{ id: 5, url: "https://example.org/files", incognito: false }],
    );
    render(<PopupMedia />);
    await screen.findByText("Không thấy media nào trên trang này");
    fireEvent.click(screen.getByRole("button", { name: "Từ mọi tab" }));
    await waitFor(() =>
      expect(chromeApi.tabs.create).toHaveBeenCalledWith({
        url: "http://127.0.0.1:17480/downloads/add/files?id=res_42",
      }),
    );
  }, 15_000);

  it("uses an empty page URL when downloading from a tab without url", async () => {
    bgMedia = [{ kind: "file", url: "https://media.xiph.org/solo.mp4", title: "solo.mp4", protected: false }];
    chromeApi.tabs.query.mockResolvedValue([{ id: 4 }]);
    render(<PopupMedia />);
    await screen.findByText("solo.mp4");
    fireEvent.click(screen.getByRole("button", { name: "Tải solo.mp4" }));
    await waitFor(() =>
      expect(mocks.call).toHaveBeenCalledWith(
        "POST",
        "/captures",
        expect.objectContaining({ page: "", link: "https://media.xiph.org/solo.mp4" }),
        [["Idempotency-Key", "sha256-key"]],
      ),
    );
  });
});
